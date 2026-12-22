# ADR-0002: Guardrails for agents that call models

- **Status:** Accepted; amended 2026-12-21 for the agent platform
- **Date:** 2026-12-13

## Context

A service built on language models fails in ways other services do not: a prompt change makes answers worse without an error, a loop spends money, an instruction hidden in a document misleads the agent, or a provider slows down. The platform should prevent these by default, so that each team does not have to.

## Decision

| Guardrail | How the platform meets it | Status |
|---|---|---|
| Versioned prompts and evals | Prompt versions and eval sets are files in the agent folder. `lab experiment` compares versions on them. | Met |
| Evals block a merge | An experiment below its pass rate fails the pull request. | Stage 4 |
| Token, time and cost limits | Every run has limits on model calls, tokens and time. Every experiment has a cost cap. | Met |
| Provider failures | The model client retries, then a `fallback` model answers. This replaces the circuit breaker first planned: it needs no shared state, and gadk already provides both. | Changed |
| Telemetry | Traces and metrics follow the OpenTelemetry `gen_ai.*` names, over OTLP. Alerts cover errors, latency, refused requests and token use. | Met |
| Untrusted content and powerful tools | Teams keep system instructions apart from content that users, documents or tools supply. No model gets a tool that changes administrative systems unless a policy check or a person approves each call. The platform does not check either rule yet; an approval step for such tools is left to a later stage. | Team |
| Validated output | Each team validates structured output before another system acts on it. | Team |
| Personal data | Each team removes it before it reaches a model. The platform does not log message content. | Team |

Tools are limited too: an agent's only remote tools are those in `tools.yaml`, plus the model provider's built-in search, maps and URL tools. Experiments use the test endpoints of the tools in `tools.yaml`, and no configuration can start a program.

The handoff checklist asks each team to confirm the last three rows.

## Consequences

- Teams get limits and telemetry without writing code, and can tighten the limits in `deploy.yaml`.
- A run that reaches a limit fails visibly. Teams with long tasks must raise their limits.
- The last three guardrails depend on each team until the platform can enforce them.
