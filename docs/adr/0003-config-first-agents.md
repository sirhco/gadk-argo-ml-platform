# ADR-0003: Agents are configuration

- **Status:** Accepted
- **Date:** 2026-12-21

## Context

Researchers should be able to change an agent and compare versions quickly. If each agent were a Rust program, every change would need a compiler, a build and a new image.

## Decision

An agent is a folder of YAML files that one generic runner loads. The agent format is the one gadk's `gadk-configurable` crate reads, which follows Google's ADK. The platform adds `models.yaml` and `tools.yaml`, so that agents use names and the team decides what they mean, and `instruction_prompt`, which names a versioned prompt.

All files reject unknown keys. Tools that start programs, escape the run limits or need compiled functions are not allowed.

Considered and not chosen:

- **A crate per agent.** Most flexible, but slow to change and needs Rust. Special behavior belongs in a tool service instead, which can be written in any language.
- **An own agent format.** It would need its own documentation and would not match other ADK tools.

## Consequences

- A prompt or model change needs no build, and one image serves every agent.
- Custom logic runs outside the runner, behind MCP or OpenAPI.
- The gadk loader is now a public dependency; its format changes affect every team.
