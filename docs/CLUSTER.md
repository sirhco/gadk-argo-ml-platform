# Experiments on a cluster

`lab submit` runs an experiment as a Kubernetes job, with the files as they are on the laptop, and stores its report in Cloud Storage. The first part of this guide is for the operator who sets that up. [Run an experiment](#run-an-experiment) is for the researcher.

The cluster needs Kubernetes 1.28 or later, and nothing has to be installed in it. Operators and researchers need `kubectl` 1.28 or later.

What is tested, on a local cluster with a stand-in for Cloud Storage: the files in `deploy/experiments` from a local copy, the role `researcher`, the `lab` commands with `fake` models, and a job that gets a key from the Secret. **Not tested:** fetching those files from GitHub, access for a group, the key file, a real model, the effect of the network policy, the pull secret, the Google credentials Secret, GKE and a real bucket. So try your setup with a small experiment first, once with a `fake` model and once with a real one.

## Set up a team

Each team gets a namespace of its own.

> **Everyone who can create jobs in a namespace can use everything in it.** That covers every key, and every permission of every service account: whatever you grant to one of them, each researcher gets too. Kubernetes works that way. Give each team its own namespace, its own keys and its own spending limits at the model provider.

Replace these names in the commands:

| Name | Replace with |
|---|---|
| `team-a` | The team's namespace |
| `team-a@example.com` | The group of its researchers |
| `team-a-evals` | A bucket name that nobody else has |
| `PROJECT_ID`, `PROJECT_NUMBER` | The Google Cloud project of the cluster: its ID, and the number that `gcloud projects describe PROJECT_ID --format="value(projectNumber)"` prints |

### 1. Create the namespace

This also creates the jobs' service account `experiment`, the role `researcher`, the quota and the network policy. Name a release tag, so that later changes do not surprise you. `kubectl` needs `git` to fetch it.

```bash
mkdir team-a && cat > team-a/kustomization.yaml <<'YAML'
namespace: team-a
resources:
  - https://github.com/sirhco/gadk-ml-platform//deploy/experiments?ref=v0.2.0
YAML
kubectl apply -k team-a
```

### 2. Store the keys

Skip this step if no model or tool needs a key.

Write the keys to a file outside the team folder, one `NAME=value` on each line, without quotes. Each name is the environment variable that `models.yaml` or `tools.yaml` names, such as `OPENAI_API_KEY`.

```bash
kubectl -n team-a create secret generic experiment-keys --from-env-file=team-a.keys
```

Then delete the file. Do not use `--from-file` for a key: it keeps the line end of the file, and calls with such a key fail.

A job of `lab submit` gets only the keys that its experiment needs.

### 3. Allow the researchers in

```bash
kubectl -n team-a create rolebinding researchers --role=researcher --group=team-a@example.com
```

Use `--user=<name>` for one person. They can create, list, follow and stop jobs. They cannot read Secrets directly, start a shell in a pod or change the quota.

On GKE:

- A group works only after you set up [Google Groups for RBAC](https://docs.cloud.google.com/kubernetes-engine/docs/how-to/google-groups-rbac).
- To connect, researchers need the IAM role `roles/container.clusterViewer` on the project. A stronger IAM role can give them more than the role `researcher` does, in every namespace.

### 4. Create the bucket

Create one for each team. The jobs may only create objects in it.

```bash
gcloud storage buckets create gs://team-a-evals --project=PROJECT_ID --location=us --uniform-bucket-level-access
```

On GKE, the jobs sign in with [Workload Identity Federation for GKE](https://docs.cloud.google.com/kubernetes-engine/docs/how-to/workload-identity). Autopilot always has it. On a Standard cluster, enable it for the cluster and for every node pool that can run these jobs, because `lab` does not choose the nodes. Then:

```bash
member="principal://iam.googleapis.com/projects/PROJECT_NUMBER/locations/global/workloadIdentityPools/PROJECT_ID.svc.id.goog/subject/ns/team-a/sa/experiment"
gcloud storage buckets add-iam-policy-binding gs://team-a-evals \
  --role=roles/storage.objectCreator --member="$member" --condition=None
```

For Gemini or Claude on Vertex AI, also:

```bash
gcloud projects add-iam-policy-binding PROJECT_ID \
  --role=roles/aiplatform.user --member="$member" --condition=None
```

These roles belong to the names, not to one cluster: a service account `experiment` in a namespace `team-a` of another cluster in this project has them too.

For another kind of cluster, see [Without Workload Identity](#without-workload-identity).

Researchers who read the reports need `roles/storage.objectViewer` on the bucket. Whoever can read the bucket can read the prompts and conversations of every experiment, because a copy of the inputs is stored there too.

By default, that includes everyone with the basic role Viewer, Editor or Owner on the project, through the bucket's `legacy` roles for `projectViewer`, `projectEditor` and `projectOwner`. Roles granted on the project, or on a folder or organization above it, count too. These commands show both:

```bash
gcloud storage buckets get-iam-policy gs://team-a-evals
gcloud projects get-ancestors-iam-policy PROJECT_ID
```

### 5. Give the team its `cluster.yaml`

It goes beside `models.yaml`:

```yaml
namespace: team-a
image: ghcr.io/sirhco/gadk-ml-platform/runner@sha256:…   # the whole digest, from the release notes
reports: gs://team-a-evals/lab
env: { GOOGLE_CLOUD_PROJECT: my-project }                # the project for Vertex AI
```

`env` is not for secrets: everyone who can list the jobs can read it. It takes only four settings. A variable that holds a key must not be there as well; `lab submit` refuses that. [The contract](DATA_CONTRACTS.md#clusteryaml) lists every key.

`lab validate` checks the file without contacting the cluster.

### The image

Take the image and `lab` from the same release. The image is for `linux/amd64` only, so the cluster needs nodes of that kind. The cluster must be able to pull the image. If the package on ghcr.io is not public, add a pull secret. The token must be a personal access token (classic) with only the scope `read:packages`; ghcr.io takes no fine-grained one. In an editor, write a file `ghcr.json` outside the team folder, with your GitHub user and the token:

```json
{ "auths": { "ghcr.io": { "username": "USER", "password": "TOKEN" } } }
```

```bash
kubectl -n team-a create secret generic ghcr --type=kubernetes.io/dockerconfigjson --from-file=.dockerconfigjson=ghcr.json
kubectl -n team-a patch serviceaccount experiment -p '{"imagePullSecrets":[{"name":"ghcr"}]}'
```

Then delete the file.

### Without Workload Identity

On a cluster outside GKE, give the jobs the key of a Google service account that has only the roles of step 4. Keep the file outside the team folder. It must be named `credentials.json`:

```bash
kubectl -n team-a create secret generic google --from-file=credentials.json
```

Then delete the file, and add `google_credentials_secret: google` to `cluster.yaml`.

Such a key works until you delete it, so replace it regularly. The configuration file that Google describes for Workload Identity Federation with other Kubernetes clusters does not work here: it needs a token file in the pod, and the job has none.

### Network

The network policy refuses all connections to the jobs, if the cluster's network enforces such policies. Outgoing connections are open, because experiments call models, tools at their `test` endpoints and Cloud Storage. You can add a policy of your own for them. On GKE it must allow the metadata server, or the jobs cannot sign in.

## Run an experiment

You need `kubectl`, access to the cluster and the team's `cluster.yaml`.

```bash
lab submit my-bot first            # run it and follow it
lab submit my-bot first --detach   # only print the job's name
lab jobs                           # the jobs and their states
lab logs <job>                     # print the output and follow it
lab stop <job>                     # stop it; what has finished is stored
```

`lab` uses the current context of `kubectl`, and first prints that and the namespace. `--context` chooses another. If your cluster needs a login, sign in before: `lab` cannot show a question of `kubectl`, and ends a call that has no answer after 45 seconds.

Ctrl-C ends only `lab`, and the job goes on. Before `lab submit` has printed the job's name, Ctrl-C also removes the job. `lab` says what it knows of the job.

To browse the reports, install [gadk-console](https://github.com/sirhco/gadk-rust/tree/main/crates/gadk-console) and sign in with `gcloud auth application-default login`:

```bash
gadk-console --project my-project --reports gs://team-a-evals/lab
```

Its pages for traces and logs also need `roles/cloudtrace.user` and `roles/logging.viewer` on that project, and the Cloud Trace and Cloud Logging APIs enabled there.

### What is sent

`lab submit` sends the experiment and its eval set, `models.yaml`, `tools.yaml` and the OpenAPI documents it names, and **every file of the agent folder** whose path has no part that starts with `.`. A copy goes to the bucket. Keep keys out of all these files.

Keep reports out of the agent folder too. Those that `lab experiment --out` stored there are sent as well, with their conversations, and they change the hash of the inputs. The default place, `.lab/reports` in the team folder, is fine.

It refuses:

- a file outside the team folder, also when a link leads there;
- a link that leads to a hidden file or into a hidden folder;
- an agent file that the experiment uses, when a link inside the agent folder leads to it.

A hard link looks like any other file, so `lab` cannot recognize one. Never make a hard link to a file that holds a key.

### Stopping

A stopped job has 60 seconds. Model calls in progress get 10 of them, then the partial report is stored. A job that had not started is deleted, and nothing ran.

If a node is lost, `lab stop` follows its pod for as long as Kubernetes keeps it, which can be long. Ctrl-C ends the waiting; the job stays marked for deletion.

`lab logs` tries again when the output breaks off. While a node does not serve the output, it can do so without a message. `lab jobs` shows the job's state as Kubernetes knows it.

### When results may be missing

The results are stored once, at the end. If `lab` says that storing them failed, or that a job is lost or its result unknown, the report may still be in the bucket. **Look there before you pay for the experiment again.** When storing failed, the message gives the names to look for. Otherwise look for a report that starts with the experiment's name:

```bash
gcloud storage ls "gs://team-a-evals/lab/experiments/first-*"
```

## Limits

| Limit | Value | Where |
|---|---|---|
| Unfinished jobs | 10 | `pods` in `deploy/experiments/quota.yaml`. More jobs wait and start by themselves, which can take a few minutes after a place is free. |
| Jobs in all | 200 | `count/jobs.batch` in the same file. Finished jobs count until they are removed, 24 hours after their end. When the namespace is full, `lab submit` ends with an error. |
| Time of one experiment | 1 hour | `time_limit_seconds` in `cluster.yaml`, at most a day. Waiting for room does not count. The partial report is stored. |
| Cost of one experiment | `max_cost_usd` | In the experiment's file, where it is required. Calls in progress can go past it. |
| Size of its files | 1,000,000 bytes | Fixed, because a ConfigMap holds little more |
| Paths of its files | 1,000,000 bytes, counting 100 more for each file | Fixed. Enough for some thousands of files. |

When a job waits or fails, see [the runbook](RUNBOOK.md#experiment-job-does-not-finish).

## Remove a team

This deletes the namespace with its jobs, keys and role binding. Running experiments stop.

```bash
kubectl delete -k team-a
```

The bucket and the Google roles stay. Remove the roles too: a new namespace with the same name would have them again.
