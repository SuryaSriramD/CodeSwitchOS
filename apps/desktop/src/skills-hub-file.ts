export const SKILL_PORTABLE_MAX = 24 * 1024 * 1024;
export async function readSkillFile(file: File): Promise<string> {
  if (file.size === 0 || file.size > SKILL_PORTABLE_MAX)
    throw new Error("Choose a nonempty portable bundle of at most 24 MiB.");
  const bytes = await file.arrayBuffer();
  if (bytes.byteLength !== file.size)
    throw new Error(
      "The selected file changed while reading. Choose it again.",
    );
  try {
    const content = new TextDecoder("utf-8", {
      fatal: true,
      ignoreBOM: true,
    }).decode(bytes);
    if (new TextEncoder().encode(content).byteLength !== bytes.byteLength)
      throw new Error();
    return content;
  } catch {
    throw new Error(
      "The portable bundle must contain valid UTF-8 JSON. Its files may contain binary data encoded as base64.",
    );
  }
}
export async function skillSha256(content: string): Promise<string> {
  return Array.from(
    new Uint8Array(
      await crypto.subtle.digest("SHA-256", new TextEncoder().encode(content)),
    ),
  )
    .map((n) => n.toString(16).padStart(2, "0"))
    .join("");
}
