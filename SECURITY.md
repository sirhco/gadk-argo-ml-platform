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
- **Secrets stay in the environment.** Files name environment variables. `task sec` scans the Git history and the working tree.
- **Small image.** The container runs as a non-root user and has no shell.
- **Supply chain.** CI fails on known vulnerabilities in dependencies. Releases have checksums, an SBOM and build provenance.

## What stays with each team

- Review agent files like code. Their tools are limited to the list above, but `generate_content_config` can still name a place for the provider to write output (`generationoutputconfig.outputuriprefix`) or files for it to read (file URIs in `systeminstruction`).
- Model output is untrusted. Validate it before another system acts on it.
- Remove personal data before it reaches a model, and check each provider's retention terms.
- A tool with a `live` endpoint acts with the runner's credentials. Give those the least access that works.
