# Security Policy

## Supported Versions

Security fixes are applied to the `main` branch and the latest tagged release (`v*.*.*`).

## Reporting a Vulnerability

Do **not** open public GitHub Issues or Pull Requests for suspected security vulnerabilities.

Instead, report vulnerabilities privately through **GitHub Security Advisories** (`Security` -> `Report a vulnerability` on this repository) or contact the owning Platform Security team directly with:
- Affected file(s), stack (`go`, `rust`, `dotnet`, `python`, `typescript`), or workflow
- Minimal reproduction steps or proof-of-concept payload (redacted of any production secrets or customer PII)
- Assessed impact (authentication bypass, replay-window bypass, DoS/unbounded memory, supply-chain vulnerability)

### Response & Remediation Targets

| Severity | Initial Acknowledgement | Target Remediation |
|---|---|---|
| Critical | Within 24 hours | 48 hours (emergency patch + release) |
| High | Within 48 hours | 7 days |
| Medium | Within 5 business days | 30 days |
| Low | Within 10 business days | Next scheduled release |

## Built-In Hardening & Supply-Chain Controls

- **Authenticate before parsing:** Constant-time HMAC-SHA256 verification (with dual-secret zero-downtime rotation) and replay-window validation execute before JSON unmarshalling or state writes.
- **Zero committed secrets:** Enforced continuously via `gitleaks` in CI (`azure-pipelines.yml` and `.github/workflows/ci.yml`), `task sec`, and `scripts/verify-handoff.sh`.
- **Vulnerability & fuzz gates:** CI fails closed on `govulncheck` CVEs, `cargo-audit` vulnerabilities, race-detector errors (`-race`), and fuzz smoke crashes.
- **Signed release provenance:** Tagged releases generate SHA-256 checksums, CycloneDX SBOMs (`sbom.cdx.json`), and SLSA build provenance attestations via `.github/workflows/release.yml`.
