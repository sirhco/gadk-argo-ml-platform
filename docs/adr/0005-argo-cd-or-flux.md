# ADR-0005: Argo CD or Flux, chosen by the operator

- **Status:** Accepted
- **Date:** 2026-12-22

## Context

ADR-0004 planned delivery with Argo CD only. Many teams already run Flux, and a platform that others deploy should not make them change their GitOps tool.

## Decision

Support both Argo CD and Flux v2. An operator picks one per cluster.

- **One shared part.** The Kustomize folders of the agents are the same for both tools. Only annotations that keep old files from being deleted name them, both at once.
- **Two thin parts.** Each tool gets its own small folder with only its own resources: `Application` and `AppProject` for Argo CD; a source and `Kustomization` objects for Flux. There is no Helm chart: patches of single fields are enough, and the files in Git are what the cluster gets.
- **One flow in Git.** `lab` writes the files, and a person opens a pull request. CI builds no image per agent. The runner's digest changes in the same way, with `lab env update`. Neither tool's image updater is needed, so promotion and rollback work the same way in both.
- **Equal support.** Stage 3 runs the same delivery test on a local cluster once with each tool. A feature that works with only one of them is documented as such.

Stage 3 pins the exact versions, starting from the latest stable release of each.

- **One canary tool.** Argo Rollouts runs under both, so canaries work the same way and there is one set of runbook steps.

## Consequences

- Stages 1 and 2 do not change: neither depends on a GitOps tool.
- Stage 3 grows by one adapter, a second delivery test and a few runbook steps for each tool.
- The repository's name should not contain one of the tools. The planned name is `gadk-ml-platform`.
