# ADR-0005: Argo CD or Flux, chosen by the operator

- **Status:** Accepted
- **Date:** 2026-12-22

## Context

ADR-0004 planned delivery with Argo CD only. Many teams already run Flux, and a platform that others deploy should not make them change their GitOps tool.

## Decision

Support both Argo CD and Flux v2. An operator picks one per cluster.

- **One shared part.** The Helm chart, the values per environment and the agent folders are the same for both tools and name neither.
- **Two thin parts.** Each tool gets its own small folder with only its own resources: `Application` and `AppProject` for Argo CD; sources, `Kustomization` and `HelmRelease` for Flux.
- **One flow in Git.** CI builds the image and opens a pull request that changes the digest. Neither tool's image updater is needed, so promotion and rollback work the same way in both.
- **Equal support.** Stage 3 runs the same delivery test on a local cluster once with each tool. A feature that works with only one of them is documented as such.

Stage 3 pins the exact versions, starting from the latest stable release of each.

## Open

The canary tool: Argo Rollouts under both, or Argo Rollouts with Argo CD and Flagger with Flux. The stage 3 spec decides.

## Consequences

- Stages 1 and 2 do not change: neither depends on a GitOps tool.
- Stage 3 grows by one adapter, a second delivery test and a second set of runbook steps.
- The repository's name should not contain one of the tools. The planned name is `gadk-ml-platform`.
