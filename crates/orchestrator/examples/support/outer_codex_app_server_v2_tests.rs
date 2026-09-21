use super::*;

#[derive(Debug, PartialEq, Eq)]
enum Form {
    Atom(String),
    Quoted(String),
    List(Vec<Form>),
}

fn forms(bytes: &[u8]) -> std::result::Result<Vec<Form>, &'static str> {
    if bytes.len() > 16 * 1024 || !bytes.is_ascii() {
        return Err("policy bound");
    }
    struct Parser<'a> {
        input: &'a [u8],
        offset: usize,
        nodes: usize,
    }
    impl Parser<'_> {
        fn whitespace(&mut self) {
            loop {
                while self
                    .input
                    .get(self.offset)
                    .is_some_and(u8::is_ascii_whitespace)
                {
                    self.offset += 1;
                }
                if self.input.get(self.offset) != Some(&b';') {
                    break;
                }
                while self.input.get(self.offset).is_some_and(|b| *b != b'\n') {
                    self.offset += 1;
                }
            }
        }
        fn form(&mut self, depth: usize) -> std::result::Result<Form, &'static str> {
            self.whitespace();
            if depth > 32 || self.nodes >= 2048 {
                return Err("form bound");
            }
            self.nodes += 1;
            match self.input.get(self.offset).copied() {
                Some(b'(') => {
                    self.offset += 1;
                    let mut children = Vec::new();
                    loop {
                        self.whitespace();
                        match self.input.get(self.offset) {
                            Some(b')') => {
                                self.offset += 1;
                                return Ok(Form::List(children));
                            }
                            None => return Err("unclosed list"),
                            _ => children.push(self.form(depth + 1)?),
                        }
                    }
                }
                Some(b'"') => {
                    self.offset += 1;
                    let mut text = String::new();
                    loop {
                        let next = *self.input.get(self.offset).ok_or("unclosed quote")?;
                        self.offset += 1;
                        match next {
                            b'"' => return Ok(Form::Quoted(text)),
                            b'\\' => {
                                let escaped = *self.input.get(self.offset).ok_or("bad escape")?;
                                if !matches!(escaped, b'"' | b'\\') {
                                    return Err("unreviewed escape");
                                }
                                self.offset += 1;
                                text.push(escaped as char);
                            }
                            x if x.is_ascii_control() => return Err("control in quote"),
                            x => text.push(x as char),
                        }
                    }
                }
                Some(b')') | None => Err("unexpected list end"),
                Some(_) => {
                    let start = self.offset;
                    while self
                        .input
                        .get(self.offset)
                        .is_some_and(|b| !b.is_ascii_whitespace() && !b"();\"".contains(b))
                    {
                        self.offset += 1;
                    }
                    if self.offset == start {
                        return Err("empty atom");
                    }
                    Ok(Form::Atom(
                        std::str::from_utf8(&self.input[start..self.offset])
                            .map_err(|_| "non-ASCII atom")?
                            .into(),
                    ))
                }
            }
        }
    }
    let mut parser = Parser {
        input: bytes,
        offset: 0,
        nodes: 0,
    };
    let mut result = Vec::new();
    loop {
        parser.whitespace();
        if parser.offset == bytes.len() {
            return Ok(result);
        }
        let form = parser.form(0)?;
        if !matches!(form, Form::List(_)) {
            return Err("top-level list required");
        }
        result.push(form);
    }
}

fn exact_delta(original: &[u8], revised: &[u8]) -> std::result::Result<(), &'static str> {
    let baseline = forms(original)?;
    let mut revised = forms(revised)?;
    let mut addition = forms(b"(allow file-read-metadata (literal \"/etc\"))")?;
    let addition = addition.pop().ok_or("missing delta")?;
    if baseline.contains(&addition) || revised.iter().filter(|rule| **rule == addition).count() != 1
    {
        return Err("delta must be new and unique");
    }
    revised.retain(|rule| *rule != addition);
    if baseline != revised {
        return Err("additional policy change");
    }
    Ok(())
}

#[test]
fn parsed_policy_adds_only_literal_etc_metadata() {
    exact_delta(V1_POLICY, POLICY).unwrap();
    assert_eq!(digest(V1_POLICY), V1_POLICY_SHA256);
    assert_ne!(digest(POLICY), V1_POLICY_SHA256);
    assert_eq!(
        V1_RESULT_SHA256,
        "0f973a4ae804cbeee264c8ac19a21640843e5590c8dc6debfe869a738eeba358"
    );
}

#[test]
fn scope_guard_rejects_data_subtree_process_or_duplicate_grants() {
    for extra in [
        "(allow file-read-data (literal \"/etc\"))",
        "(allow file-read* (subpath \"/etc\"))",
        "(allow file-read* (subpath \"/private/etc\"))",
        "(allow file-read-data (literal \"/private/etc/codex/requirements.toml\"))",
        "(allow mach-lookup)",
        "(allow network*)",
        "(allow process-exec)",
        "(allow file-read-metadata (literal \"/etc\"))",
    ] {
        let mut widened = POLICY.to_vec();
        widened.extend_from_slice(extra.as_bytes());
        assert!(exact_delta(V1_POLICY, &widened).is_err(), "{extra}");
    }
    assert!(exact_delta(V1_POLICY, V1_POLICY).is_err());
}

#[test]
fn policy_parser_handles_comments_and_rejects_malformed_forms() {
    assert_eq!(
        forms(b"; comment\n(allow x ; mid-line\n(literal \"a; b\"))").unwrap(),
        forms(b"( allow x ( literal \"a; b\" ) )").unwrap()
    );
    for invalid in [
        b"(allow".as_slice(),
        b")",
        b"(x \"unclosed)",
        b"(x \"bad\\q\")",
        b"atom",
    ] {
        assert!(forms(invalid).is_err());
    }
}
