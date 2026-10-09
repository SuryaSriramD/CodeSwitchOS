# Initial native GitHub adapter reservation

Source implementation policy only. It authorizes no existing account, project, live connection, credential, dispatch or beta activation. Existing schema9 namespaces remain unchanged.

Exact HTTPS endpoint: https://api.githubcopilot.com/mcp/readonly . Redirects, other hosts/ports, insiders endpoints, arbitrary endpoint input and automatic linked-URL retrieval are excluded. Adapter version, exact endpoint, native method/argument policy and the exact authenticated repository are bound in configuration identity. Catalog annotations do not supply effect classification or publication approval.

Initial tool policy: issue_read permits get/get_comments/get_labels; get_file_contents permits the selected repository with bounded literal path/ref/commit; pull_request_read permits explicitly coded documented read methods only. Native closed argument codecs require the authenticated selected owner/repository, reject unknown fields and routing overrides, and bound all path/ref/SHA/page/cursor values. Any broader tool or remote write requires a separate qualified native policy and actual publication-approval owner. Account selection and project repository authorization remain separate.

Primary source inspected 9 October2026: [GitHub hosted-server documentation](https://raw.githubusercontent.com/github/github-mcp-server/main/docs/remote-server.md) identifies the exact hosted endpoint and readonly suffix. [GitHub MCP tool reference](https://raw.githubusercontent.com/github/github-mcp-server/main/README.md) specifies tool names, read methods and argument fields. This is a conservative local implementation selection from those sources, not evidence that a remote catalog has been qualified or that the provider enforces the local grant.
