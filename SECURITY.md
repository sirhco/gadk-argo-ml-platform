# Security policy

## Supported versions

Fixes go to `main` and the latest release.

## Report a vulnerability

Do not open a public issue. Use **Security > Report a vulnerability** on this repository, and include:

- the affected file, command or route
- the smallest steps that reproduce it, without real secrets or personal data
- the impact, for example bypassed authentication, a bypassed limit or a leaked secret

| Severity | Acknowledged within | Fixed within |
|---|---|---|
| Critical | 24 hours | 48 hours |
| High | 48 hours | 7 days |
| Medium | 5 business days | 30 days |
| Low | 10 business days | Next release |

## Built-in protection

- **Authentication before parsing.** Outside local mode the runner needs an authenticator, and rejects a request before it reads the body.
- **Limits.** Concurrent runs, and the model calls, tokens and time of each run, are bounded.
- **No programs from configuration.** An agent folder cannot start a process. Its only remote tools are those in `tools.yaml`, plus the model provider's built-in search, maps and URL tools.
- **Users stay apart.** Unless `act_as_users` is true, a caller acts only as itself, and requests cannot write the `app:` state that all users share. History sent with a new session decides nothing about what runs.
- **A tool's token does not come back.** When a tool's server repeats it, it is replaced by `<redacted>`. The rest of a tool's result stays in the events of a run.
- **Secrets stay in the environment.** Files name environment variables. `task sec` scans the Git history and the working tree.
- **Small image.** The container runs as a non-root user and has no shell.
- **Supply chain.** CI fails on known vulnerabilities in dependencies. Releases have checksums, an SBOM and build provenance, and the runner image has build provenance too.

## What stays with each team

- Review agent files like code. Their tools are limited to the list above, but `generate_content_config` can still name a place for the provider to write output (`generationoutputconfig.outputuriprefix`) or files for it to read (file URIs in `systeminstruction`).
- Model output is untrusted. Validate it before another system acts on it.
- `act_as_users: true` trusts every allowed service account with all users and with the `app:` state they share. A gateway must check who its users are and must not pass on `app:` keys that they send.
- Tools and `output_key` can still write `app:` state, and users influence both through the conversation. Do not use an `app:` key in an instruction if one of them writes it.
- The model reads the history sent with a new session and can be misled by it.
- Remove personal data before it reaches a model, and check each provider's retention terms.
- A tool with a `live` endpoint acts with the runner's credentials. Give those the least access that works.
