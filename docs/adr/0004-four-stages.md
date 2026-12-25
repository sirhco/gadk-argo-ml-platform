# ADR-0004: Four stages and two ways to roll out

- **Status:** Accepted
- **Date:** 2026-12-21

## Context

The goal is a platform like Kubeflow but much lighter: experiments, delivery and serving on GKE, managed through Git. Building it all before anyone can use it would be slow and hard to correct.

## Decision

Build it in four stages. Each is useful alone.

1. **Local lab.** The agent format, the runner, `lab` and the image.
2. **Cluster experiments.** The same experiments as Kubernetes jobs, with reports in Cloud Storage.
3. **Delivery**, in two parts. 3a: Kustomize folders, Argo CD or Flux ([ADR-0005](0005-argo-cd-or-flux.md)), and canary releases, tested on a local cluster. 3b: prompt rollouts to a share of sessions, with a rollback that merges by itself.
4. **Google Cloud.** Terraform for GKE, Workload Identity, promotion between environments, and evals that block a merge.

Two rollout mechanisms, because two kinds of change carry different risks:

- **Code, model, tool and limit changes** roll out as a new pod revision through a canary that is stopped when errors or latency rise.
- **Prompt changes** roll out inside running pods, through gadk's prompt labels. A share of sessions gets the new version, and a session stays on one version while that share stays the same. When a check fails, a pull request that returns to the old version merges by itself.

That automatic merge does not exist yet. Today `AGENTS.md` requires a person's approval for every rollback by hand, and `.github/ruleset.json` requires two reviews. Stage 3b must change both, for exactly this case: a pull request that only returns a prompt label to its previous version. Until then a person approves it.

A canary that goes back by itself needs no approval, because it changes nothing in Git and returns to the version that people approved. Promoting or stopping one by hand does.

Delivery uses GitHub Actions for CI, and Argo CD or Flux in the cluster. Sessions are in Postgres, so any pod can continue any conversation.

Serving our own models is not in these stages. Such a server joins through `models.yaml` as an OpenAI-compatible endpoint.

## Consequences

- Researchers can work from stage 1, before a cluster exists.
- The agent folder is the contract between stages, so changes to it need care.
- Operators must know both rollout mechanisms; the runbook covers each once it is built.
