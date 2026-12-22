# Agent Runtime, Phase 1: gadk 0.6.1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give gadk the hooks the agent platform needs: a published YAML agent loader with pluggable models and prompts, clean shutdown, a readiness route and evaluator plugins.

**Architecture:** All work is in `../adk-rust`. The loader gains a builder whose settings live in the existing `Registry`; strict decoding is an option of the YAML crate. Server lifecycle code is one new module that the launcher also uses.

**Tech Stack:** Rust 2024, tokio, axum, serde.

**Phases:** this is phase 1 of 3 for `docs/orchestration/specs/2026-12-21-agent-runtime-design.md`. Phase 2 (repository cleanup) does not depend on it. Phase 3 (runtime and CLI) does.

## Global Constraints

- Rust edition 2024; `rust-version = "1.95"`; toolchain pinned to 1.99.1 in `mise.toml` and CI.
- gadk crates from crates.io at `0.6.1` or later within `0.6`. Until 0.6.1 is published, a git
  dependency pinned to a full commit SHA is allowed on the feature branch, never on `main`.
- gadk changes for 0.6.1 are additive: no public item removed, renamed or changed in signature,
  and no public field added to a struct that callers can build with a literal. `gadk-configurable`
  and `gadk-goyaml` are exempt, because they have never been published.
- Only the owner publishes gadk, pushes to its remote or merges to its `main`.
- This repository stays MIT licensed. gadk is Apache-2.0.
- `unsafe_code = "forbid"` in every crate here; `cargo clippy -- -D warnings` passes.
- GitHub Actions is the only CI system.
- Tests and CI need no cloud credentials and make no model calls.
- Docs describe gadk as a community Rust ADK, never as a Google product.
- `lab` is the CLI name; the image and binary are named `runner`.
- No secret values in any config file; files name environment variables instead.

Also, in this repository (`../adk-rust`): commit subjects follow `fix(prompts): …`; new files carry the Apache header shown in the diffs; `unwrap`, `expect` and `panic` are denied outside tests.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R1: ConfigMap volumes load once and update | Task 1 |
| R2: loader and YAML crate publishable, façade feature, conformance feature | Task 4, Task 8 |
| R3: model resolver | Task 3 |
| R4: instruction resolver and `instruction_prompt` | Task 3 |
| R5: strict mode names file and key path | Task 2, Task 3 |
| R6: default behavior unchanged | Task 3, Task 4 |
| R7: shutdown signal, readiness, launcher drain | Task 6, Task 7 |
| R33: evaluator plugins | Task 5 |

R8 to R32 and R34 belong to phases 2 and 3.

---
### Task 1: Commit the ConfigMap fix

**Implements:** R1

**Files:**
- Modify: `crates/gadk-prompts/src/file.rs` — `walk`, and the test `file_store_reads_a_configmap_volume_once_and_sees_its_updates`
- Modify: `CHANGELOG.md` — `[Unreleased]`

**Interfaces:**
- Consumes: nothing.
- Produces: nothing new; `FileStore` behavior only.

The change is already in the working tree of `../adk-rust` on branch `fix/prompts-configmap-mount`, uncommitted.

- [ ] **Step 1: Check that the working tree holds only this change**

Run: `git status -sb`
Expected: branch `fix/prompts-configmap-mount`, with only `CHANGELOG.md` and `crates/gadk-prompts/src/file.rs` modified. If anything else is modified, stop and ask the owner.

- [ ] **Step 2: Run its test**

Run: `cargo test -p gadk-prompts --all-features file_store_reads_a_configmap_volume_once_and_sees_its_updates`
Expected: PASS, 1 passed.

- [ ] **Step 3: Commit, then branch for the rest**

```bash
git add CHANGELOG.md crates/gadk-prompts/src/file.rs
git commit -m "fix(prompts): read a ConfigMap volume's prompts once"
git switch -c feat/agent-platform-support
```

Tasks 2 to 8 are committed on `feat/agent-platform-support`.

### Task 2: Strict decoding in `gadk-goyaml`

**Implements:** R5

**Files:**
- Modify: `crates/gadk-goyaml/src/lib.rs` — `Options`
- Modify: `crates/gadk-goyaml/src/de.rs` — `DecodeState`, `SeqWalk`, `MapWalk`
- Modify: `crates/gadk-configurable/src/config.rs` — `OPTIONS`
- Test: `crates/gadk-goyaml/tests/strict.rs`

**Interfaces:**
- Consumes: `Options { verbatim_structs, field_keys }`, `unmarshal<T: DeserializeOwned>(data: &[u8], opts: &Options) -> Result<T, Error>`.
- Produces: `Options::strict: bool` and `Options::ignored_keys: BTreeSet<(&'static str, &'static str)>` (struct name, YAML key). An unknown key is the type error `line N: unknown key a.b[0].c`.

- [ ] **Step 1: Write the failing test**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk-goyaml/tests/strict.rs b/crates/gadk-goyaml/tests/strict.rs
new file mode 100644
--- /dev/null
+++ b/crates/gadk-goyaml/tests/strict.rs
@@ -0,0 +1,81 @@
+// Copyright 2026 Chris Olson
+//
+// Licensed under the Apache License, Version 2.0 (the "License");
+// you may not use this file except in compliance with the License.
+// You may obtain a copy of the License at
+//
+//     http://www.apache.org/licenses/LICENSE-2.0
+//
+// Unless required by applicable law or agreed to in writing, software
+// distributed under the License is distributed on an "AS IS" BASIS,
+// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
+// See the License for the specific language governing permissions and
+// limitations under the License.
+#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
+
+//! [`Options::strict`]: unknown keys are errors that name the key's path.
+
+use std::collections::BTreeMap;
+
+use gadk_goyaml::{GoValue, InlineMap, Options, unmarshal};
+use serde::Deserialize;
+
+#[derive(Debug, Default, Deserialize)]
+#[serde(default)]
+struct Item {
+    name: String,
+    args: BTreeMap<String, GoValue>,
+}
+
+#[derive(Debug, Default, Deserialize)]
+#[serde(default)]
+struct Root {
+    name: String,
+    items: Vec<Item>,
+    by_name: BTreeMap<String, Item>,
+    one: Option<Item>,
+    #[serde(rename = "$gadk_goyaml::inline")]
+    rest: InlineMap,
+}
+
+fn strict() -> Options {
+    Options {
+        strict: true,
+        ..Default::default()
+    }
+}
+
+#[test]
+fn every_unknown_key_is_reported_with_its_line_and_path() {
+    let yaml =
+        b"nmae: x\nitems:\n  - name: a\n  - nmae: b\nbyname:\n  k: {bad: 1}\none:\n  worse: 2\n";
+    let err = unmarshal::<Root>(yaml, &strict()).unwrap_err();
+    assert_eq!(
+        err.to_string(),
+        "yaml: unmarshal errors:\n  line 1: unknown key nmae\n  line 4: unknown key items[1].nmae\n  \
+         line 6: unknown key byname.k.bad\n  line 8: unknown key one.worse"
+    );
+}
+
+#[test]
+fn free_form_maps_accept_every_key() {
+    let yaml = b"name: x\nitems:\n  - name: a\n    args: {any: {thing: [1, {goes: true}]}}\n";
+    let root: Root = unmarshal(yaml, &strict()).unwrap();
+    assert_eq!(root.name, "x");
+    assert_eq!(root.items[0].args.len(), 1);
+}
+
+#[test]
+fn keys_from_a_merge_are_checked_too() {
+    let yaml = b"items:\n  - &a {name: a, extra: 1}\n  - <<: *a\n    name: b\n";
+    let err = unmarshal::<Root>(yaml, &strict()).unwrap_err().to_string();
+    assert!(err.contains("unknown key items[0].extra"), "{err}");
+    assert!(err.contains("unknown key items[1].extra"), "{err}");
+}
+
+#[test]
+fn unknown_keys_are_ignored_or_collected_without_strict() {
+    let root: Root = unmarshal(b"other: 1\none: {bad: 2}\n", &Options::default()).unwrap();
+    assert_eq!(root.rest.get("other"), Some(&GoValue::Int(1)));
+    assert!(root.one.is_some_and(|o| o.name.is_empty()));
+}
````

- [ ] **Step 2: Run it to make sure it fails**

Run: `cargo test -p gadk-goyaml --test strict`
Expected: compile error, `Options` has no field named `strict`.

- [ ] **Step 3: Implement**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk-goyaml/src/de.rs b/crates/gadk-goyaml/src/de.rs
--- a/crates/gadk-goyaml/src/de.rs
+++ b/crates/gadk-goyaml/src/de.rs
@@ -92,6 +92,9 @@ pub(crate) struct DecodeState<'o> {
     /// The last map key decoded through a key cursor, when its type compares equal to the
     /// dynamically typed keys a merge records.
     pub(crate) last_key: Option<GoValue>,
+    /// The path of the value being decoded, for [`Options::strict`] (empty otherwise): a key as
+    /// written, a sequence index as `[i]`.
+    pub(crate) path: Vec<String>,
 }
 
 /// A fresh decode state.
@@ -109,6 +112,7 @@ pub(crate) fn new_decoder(opts: &Options) -> DecodeState<'_> {
         depth: 0,
         good: false,
         last_key: None,
+        path: Vec::new(),
     }
 }
 
@@ -126,7 +130,34 @@ pub(crate) struct Entered {
     depth: usize,
 }
 
+/// `path` with `key` appended, as shown in an unknown-key error (`tools[0].name`).
+fn key_path(path: &[String], key: &str) -> String {
+    let mut out = String::new();
+    for segment in path.iter().map(String::as_str).chain([key]) {
+        if !out.is_empty() && !segment.starts_with('[') {
+            out.push('.');
+        }
+        out.push_str(segment);
+    }
+    out
+}
+
 impl DecodeState<'_> {
+    /// Decodes a nested value with `segment` on the path, when the path is tracked.
+    fn nested<R>(
+        &mut self,
+        segment: Option<String>,
+        f: impl FnOnce(&mut Self) -> Result<R, Error>,
+    ) -> Result<R, Error> {
+        let Some(segment) = segment else {
+            return f(self);
+        };
+        self.path.push(segment);
+        let r = f(self);
+        self.path.pop();
+        r
+    }
+
     /// Records `line N: cannot unmarshal <tag>[ `value`] into <out_type>`, `out_type` naming the
     /// Rust target (`i64`, `String`, `Vec<u8>`, a struct name, `a sequence`, `a mapping`).
     pub(crate) fn terror(&mut self, n: &NodeData, tag: &str, out_type: &str) {
@@ -1228,6 +1259,11 @@ impl<'a, 'o> SeqWalk<'a, 'o> {
         }
     }
 
+    /// The path segment of the next item, when the path is tracked.
+    fn segment(&self) -> Option<String> {
+        self.d.opts.strict.then(|| format!("[{}]", self.idx))
+    }
+
     /// The next zero element of an array's tail, decoded from the zero node without counting a
     /// decode operation (the tail is never visited).
     fn zero_element<'de, T: DeserializeSeed<'de>>(
@@ -1261,9 +1297,13 @@ impl<'de> SeqAccess<'de> for SeqWalk<'_, '_> {
         let Some(&n) = self.items.get(self.idx) else {
             return self.zero_element(seed);
         };
+        let segment = self.segment();
         self.idx += 1;
         self.yielded += 1;
-        seed.deserialize(NodeDe::new(self.d, self.doc, n)).map(Some)
+        let doc = self.doc;
+        self.d
+            .nested(segment, |d| seed.deserialize(NodeDe::new(d, doc, n)))
+            .map(Some)
     }
 
     fn next_element<T: Deserialize<'de>>(&mut self) -> Result<Option<T>, Error> {
@@ -1271,8 +1311,12 @@ impl<'de> SeqAccess<'de> for SeqWalk<'_, '_> {
             let Some(&n) = self.items.get(self.idx) else {
                 return self.zero_element(PhantomData);
             };
+            let segment = self.segment();
             self.idx += 1;
-            let v = T::deserialize(NodeDe::new(self.d, self.doc, n))?;
+            let doc = self.doc;
+            let v = self
+                .d
+                .nested(segment, |d| T::deserialize(NodeDe::new(d, doc, n)))?;
             if self.d.good {
                 self.yielded += 1;
                 return Ok(Some(v));
@@ -1342,6 +1386,8 @@ struct MapWalk<'a, 'o> {
     given: Vec<bool>,
     stack: Vec<Task>,
     pending: Pending,
+    /// The path segment of the pending value, when the path is tracked.
+    segment: Option<String>,
 }
 
 impl<'a, 'o> MapWalk<'a, 'o> {
@@ -1355,6 +1401,7 @@ impl<'a, 'o> MapWalk<'a, 'o> {
             given: Vec::new(),
             stack: Vec::new(),
             pending: Pending::None,
+            segment: None,
         }
     }
 
@@ -1506,6 +1553,7 @@ impl<'a, 'o> MapWalk<'a, 'o> {
                         continue;
                     }
                     let Mode::Struct { name, fields } = self.mode else {
+                        self.segment = self.d.opts.strict.then(|| doc[kn].value.clone());
                         return Ok(Some(Yield::Pair(kn, vn)));
                     };
                     let Some(sname) = unmarshal_string(self.d, doc, kn)? else {
@@ -1536,8 +1584,21 @@ impl<'a, 'o> MapWalk<'a, 'o> {
                             continue;
                         }
                         self.given[fi] = true;
+                        self.segment = self.d.opts.strict.then_some(sname);
                         return Ok(Some(Yield::Field(fields[fi], vn)));
                     }
+                    let opts = self.d.opts;
+                    if opts.strict
+                        && !opts
+                            .ignored_keys
+                            .iter()
+                            .any(|(s, k)| *s == name && *k == sname)
+                    {
+                        let path = key_path(&self.d.path, &sname);
+                        self.d
+                            .terrors
+                            .push(format!("line {}: unknown key {path}", doc[kn].line));
+                    }
                     if self.inline.is_some() {
                         let v = unmarshal_value(self.d, doc, vn)?.unwrap_or_default();
                         if let Some(inline) = &mut self.inline {
@@ -1605,7 +1666,12 @@ impl<'de> MapAccess<'de> for MapWalk<'_, '_> {
 
     fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
         match std::mem::replace(&mut self.pending, Pending::None) {
-            Pending::Node(v) => seed.deserialize(NodeDe::new(self.d, self.doc, v)),
+            Pending::Node(v) => {
+                let doc = self.doc;
+                self.d.nested(self.segment.take(), |d| {
+                    seed.deserialize(NodeDe::new(d, doc, v))
+                })
+            }
             Pending::Inline(entries) => {
                 let name = match self.mode {
                     Mode::Struct { name, .. } => name,
@@ -1643,7 +1709,10 @@ impl<'de> MapAccess<'de> for MapWalk<'_, '_> {
             if !self.d.good || !self.check_key()? {
                 continue;
             }
-            let v = V::deserialize(NodeDe::new(self.d, self.doc, vn))?;
+            let doc = self.doc;
+            let v = self.d.nested(self.segment.take(), |d| {
+                V::deserialize(NodeDe::new(d, doc, vn))
+            })?;
             // A null value is stored for a key not yet present (every map serde builds is new).
             if self.d.good || self.doc.short_tag(vn) == NULL_TAG {
                 return Ok(Some((k, v)));
diff --git a/crates/gadk-goyaml/src/lib.rs b/crates/gadk-goyaml/src/lib.rs
--- a/crates/gadk-goyaml/src/lib.rs
+++ b/crates/gadk-goyaml/src/lib.rs
@@ -72,6 +72,14 @@ pub struct Options {
     /// (struct name, serde field name) → key, for fields whose YAML key differs from the default
     /// derived from the serde name.
     pub field_keys: BTreeMap<(&'static str, &'static str), &'static str>,
+    /// Whether a mapping key that no field of its struct accepts is an error, reported with the
+    /// other type errors as `line N: unknown key <path>` (`tools[0].nmae`). Keys an
+    /// [`InlineMap`] would collect are unknown too. Free-form values ([`GoValue`], maps,
+    /// [`Document`]) accept every key. yaml.v3 calls this `KnownFields`; off by default.
+    pub strict: bool,
+    /// (struct name, YAML key) pairs that [`strict`](Self::strict) accepts although the struct has
+    /// no such field.
+    pub ignored_keys: BTreeSet<(&'static str, &'static str)>,
 }
 
 impl Options {
````

In `crates/gadk-configurable/src/config.rs`, `OPTIONS` names every field of `Options`, so it no longer compiles. Replace its line `field_keys: Default::default(),` with `..Default::default()`.

- [ ] **Step 4: Run the tests**

Run: `cargo test -p gadk-goyaml && cargo test -p gadk-configurable`
Expected: all pass, with 4 in `tests/strict.rs`. The yaml.v3 parity tests pass unmodified.

- [ ] **Step 5: Commit**

```bash
cargo fmt --all --check
git add crates/gadk-goyaml crates/gadk-configurable/src/config.rs
git commit -m "feat(goyaml): report unknown keys in strict mode"
```

### Task 3: Loader builder: resolvers, allowed tools, strict mode, `check_file`

**Implements:** R3, R4, R5, R6

**Files:**
- Create: `crates/gadk-configurable/src/resolve.rs`, `crates/gadk-configurable/src/check.rs`
- Modify: `crates/gadk-configurable/src/lib.rs` — `Registries`, `Registry`, `from_config_with_ctx`, `resolve_tool_reference`
- Modify: `crates/gadk-configurable/src/config.rs` — `LlmAgentYamlConfig`, `OPTIONS`
- Modify: `crates/gadk-configurable/src/agents.rs` — `to_llm_agent_config` and the four factories
- Modify: `crates/gadk-configurable/src/workflow.rs` — `new_workflow_agent`, `resolve_node_from_yaml`
- Test: `crates/gadk-configurable/tests/builder.rs`

**Interfaces:**
- Consumes: Task 2's `Options::strict` and `Options::ignored_keys`; `gadk_engine::llm::InstructionProvider`; `gadk_model::Llm`.
- Produces: 
  - `trait ModelResolver: Send + Sync { fn resolve<'a>(&'a self, model: &'a str, agent_name: &'a str) -> BoxFuture<'a, Result<Arc<dyn Llm>, ConfigError>>; }`
  - `trait InstructionResolver: Send + Sync { fn resolve(&self, prompt: &str) -> Result<InstructionProvider, ConfigError>; }`
  - `Registry::builder() -> RegistryBuilder` with `model_resolver(Arc<dyn ModelResolver>)`, `instruction_resolver(Arc<dyn InstructionResolver>)`, `allowed_tools(impl IntoIterator<Item = impl Into<String>>)`, `strict(bool)`, `build() -> Registry`
  - `Registry::check_file(&self, path: &Path) -> Result<(), ConfigError>`

Node files (`FunctionNode`, `JoinNode`, `ToolNode`) name their type in `agent_class`, which their structs do not hold. `ignored_keys` lets strict mode accept it without adding a field, because existing tests build those structs with literals.

- [ ] **Step 1: Write the failing test**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk-configurable/tests/builder.rs b/crates/gadk-configurable/tests/builder.rs
new file mode 100644
--- /dev/null
+++ b/crates/gadk-configurable/tests/builder.rs
@@ -0,0 +1,248 @@
+// Copyright 2026 Chris Olson
+//
+// Licensed under the Apache License, Version 2.0 (the "License");
+// you may not use this file except in compliance with the License.
+// You may obtain a copy of the License at
+//
+//     http://www.apache.org/licenses/LICENSE-2.0
+//
+// Unless required by applicable law or agreed to in writing, software
+// distributed under the License is distributed on an "AS IS" BASIS,
+// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
+// See the License for the specific language governing permissions and
+// limitations under the License.
+#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
+
+//! [`Registry::builder`]: resolvers, allowed tools, strict mode and `check_file`.
+
+use std::path::{Path, PathBuf};
+use std::sync::Arc;
+
+use futures::FutureExt;
+use futures::future::BoxFuture;
+use gadk_configurable::{ConfigError, InstructionResolver, ModelResolver, Registry};
+use gadk_engine::llm::InstructionProvider;
+use gadk_engine::testutil::MockModel;
+use gadk_model::Llm;
+use parking_lot::Mutex;
+
+#[derive(Default)]
+struct Stub(Mutex<Vec<(String, String)>>);
+
+impl ModelResolver for Stub {
+    fn resolve<'a>(
+        &'a self,
+        model: &'a str,
+        agent_name: &'a str,
+    ) -> BoxFuture<'a, Result<Arc<dyn Llm>, ConfigError>> {
+        async move {
+            self.0
+                .lock()
+                .push((model.to_owned(), agent_name.to_owned()));
+            if model == "unknown" {
+                return Err(ConfigError::msg("no such model"));
+            }
+            Ok(MockModel::new(vec![]) as Arc<dyn Llm>)
+        }
+        .boxed()
+    }
+}
+
+struct Prompts;
+
+impl InstructionResolver for Prompts {
+    fn resolve(&self, prompt: &str) -> Result<InstructionProvider, ConfigError> {
+        if prompt != "greeting" {
+            return Err(ConfigError::msg(format!("no such prompt {prompt}")));
+        }
+        Ok(Arc::new(|_ctx| {
+            async { Ok("Say hello.".to_owned()) }.boxed()
+        }))
+    }
+}
+
+fn write(dir: &tempfile::TempDir, name: &str, text: &str) -> PathBuf {
+    let path = dir.path().join(name);
+    std::fs::write(&path, text).unwrap();
+    path
+}
+
+async fn load_err(r: &Registry, path: &Path) -> String {
+    match r.from_config(path).await {
+        Ok(_) => panic!("expected an error"),
+        Err(e) => e.to_string(),
+    }
+}
+
+fn strict() -> Registry {
+    Registry::builder()
+        .model_resolver(Arc::new(Stub::default()))
+        .instruction_resolver(Arc::new(Prompts))
+        .allowed_tools(["exit_loop"])
+        .strict(true)
+        .build()
+}
+
+#[tokio::test]
+async fn the_model_resolver_gets_the_model_text_and_the_agent_name() {
+    let dir = tempfile::tempdir().unwrap();
+    let path = write(&dir, "a.yaml", "name: root\nmodel: anything\n");
+    let stub = Arc::new(Stub::default());
+    let r = Registry::builder().model_resolver(stub.clone()).build();
+    assert_eq!(r.from_config(&path).await.unwrap().name(), "root");
+    assert_eq!(*stub.0.lock(), [("anything".to_owned(), "root".to_owned())]);
+    let bad = write(&dir, "b.yaml", "name: b\nmodel: unknown\n");
+    assert!(load_err(&r, &bad).await.contains("no such model"));
+}
+
+#[tokio::test]
+async fn instruction_prompt_goes_through_the_resolver() {
+    let dir = tempfile::tempdir().unwrap();
+    let ok = write(
+        &dir,
+        "a.yaml",
+        "name: a\nmodel: m\ninstruction_prompt: greeting\n",
+    );
+    strict().from_config(&ok).await.unwrap();
+
+    let both = write(
+        &dir,
+        "both.yaml",
+        "name: a\nmodel: m\ninstruction: x\ninstruction_prompt: greeting\n",
+    );
+    let lenient = Registry::builder()
+        .model_resolver(Arc::new(Stub::default()))
+        .build();
+    let e = load_err(&lenient, &both).await;
+    assert!(
+        e.contains("both.yaml") && e.contains("cannot both be set"),
+        "{e}"
+    );
+    let e = load_err(&lenient, &ok).await;
+    assert!(
+        e.contains("a.yaml") && e.contains("needs an instruction resolver"),
+        "{e}"
+    );
+}
+
+#[tokio::test]
+async fn strict_mode_names_the_file_and_the_key_path() {
+    let dir = tempfile::tempdir().unwrap();
+    write(&dir, "sub.yaml", "name: sub\nmodel: m\ndescripton: typo\n");
+    let root = write(
+        &dir,
+        "root.yaml",
+        "agent_class: SequentialAgent\nname: r\nsub_agents:\n  - config_path: sub.yaml\n",
+    );
+    let e = load_err(&strict(), &root).await;
+    assert!(
+        e.contains("sub.yaml") && e.contains("unknown key descripton"),
+        "{e}"
+    );
+
+    let nested = write(
+        &dir,
+        "nested.yaml",
+        "name: n\nmodel: m\ngenerate_content_config: {max_output_tokens: 5}\n",
+    );
+    let e = load_err(&strict(), &nested).await;
+    assert!(
+        e.contains("nested.yaml")
+            && e.contains("unknown key generate_content_config.max_output_tokens"),
+        "{e}"
+    );
+}
+
+#[tokio::test]
+async fn a_strict_workflow_loads_its_node_files() {
+    let dir = tempfile::tempdir().unwrap();
+    write(&dir, "join.yaml", "agent_class: JoinNode\nname: j\n");
+    write(
+        &dir,
+        "tool.yaml",
+        "agent_class: ToolNode\nname: t\ntool_code: exit_loop\n",
+    );
+    let wf = write(
+        &dir,
+        "wf.yaml",
+        "agent_class: Workflow\nname: w\nedges:\n  - [START, tool.yaml, join.yaml]\n",
+    );
+    strict().from_config(&wf).await.unwrap();
+    write(
+        &dir,
+        "tool.yaml",
+        "agent_class: ToolNode\nname: t\ntool_code: AgentTool\n",
+    );
+    let e = load_err(&strict(), &wf).await;
+    assert!(e.contains("tool 'AgentTool' is not allowed"), "{e}");
+}
+
+#[tokio::test]
+async fn tools_outside_the_allowed_set_are_refused() {
+    let dir = tempfile::tempdir().unwrap();
+    let ok = write(
+        &dir,
+        "ok.yaml",
+        "name: a\nmodel: m\ntools: [{name: exit_loop}]\n",
+    );
+    strict().from_config(&ok).await.unwrap();
+    let bad = write(
+        &dir,
+        "bad.yaml",
+        "name: a\nmodel: m\ntools: [{name: McpToolset}]\n",
+    );
+    let e = load_err(&strict(), &bad).await;
+    assert!(e.contains("tool 'McpToolset' is not allowed"), "{e}");
+}
+
+#[test]
+fn check_file_checks_one_file_without_loading_others() {
+    let dir = tempfile::tempdir().unwrap();
+    let r = strict();
+    for (name, text) in [
+        (
+            "seq.yaml",
+            "agent_class: SequentialAgent\nname: s\nsub_agents: [{config_path: gone.yaml}]\n",
+        ),
+        ("llm.yaml", "name: a\nmodel: m\ninstruction_prompt: any\n"),
+        (
+            "wf.yaml",
+            "agent_class: Workflow\nname: w\nedges:\n  - [START, gone.yaml]\n  - [a, {x: b}]\n",
+        ),
+        (
+            "fn.yaml",
+            "agent_class: FunctionNode\nname: f\nfunc_code: g\n",
+        ),
+        (
+            "tool.yaml",
+            "agent_class: ToolNode\nname: t\ntool_code: exit_loop\nargs: {any: 1}\n",
+        ),
+        ("join.yaml", "agent_class: JoinNode\nname: j\n"),
+    ] {
+        r.check_file(&write(&dir, name, text)).unwrap();
+    }
+    for (text, want) in [
+        ("name: a\n", "'model' is required"),
+        ("model: m\n", "'name' is required"),
+        (
+            "name: a\nmodel: m\ntools: [{nmae: x}]\n",
+            "unknown key tools[0].nmae",
+        ),
+        (
+            "name: a\nmodel: m\ntools: [{name: AgentTool}]\n",
+            "tool 'AgentTool' is not allowed",
+        ),
+        (
+            "agent_class: Workflow\nname: w\nedges: [[START]]\n",
+            "edges[0]",
+        ),
+        ("agent_class: JoinNode\nname: j\nx: 1\n", "unknown key x"),
+        ("agent_class: Nope\nname: j\n", "invalid agent class 'Nope'"),
+    ] {
+        let e = r
+            .check_file(&write(&dir, "bad.yaml", text))
+            .unwrap_err()
+            .to_string();
+        assert!(e.contains("bad.yaml") && e.contains(want), "{text}: {e}");
+    }
+}
````

- [ ] **Step 2: Run it to make sure it fails**

Run: `cargo test -p gadk-configurable --test builder`
Expected: compile error, unresolved imports `InstructionResolver` and `ModelResolver`.

- [ ] **Step 3: Implement**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk-configurable/src/agents.rs b/crates/gadk-configurable/src/agents.rs
--- a/crates/gadk-configurable/src/agents.rs
+++ b/crates/gadk-configurable/src/agents.rs
@@ -27,7 +27,7 @@ use gadk_engine::agents::sequential_agent::{self, SequentialAgentConfig};
 use gadk_engine::llm::LlmAgentConfig;
 use gadk_engine::llm_agent;
 use gadk_gemini::{ClientConfig, GeminiModel};
-use gadk_model::is_gemini_model;
+use gadk_model::{Llm, is_gemini_model};
 
 use crate::config::{
     self, AgentRefConfig, CodeConfig, LlmAgentYamlConfig, LoopAgentYamlConfig,
@@ -35,14 +35,17 @@ use crate::config::{
 };
 use crate::{AfterAgent, BeforeAgent, CallbackType, ConfigError, LoadCtx, Registry};
 
-/// Builds the engine config for an LLM agent: `model {name} is not supported` for a non-Gemini
-/// model, a [`GeminiModel`] using `GOOGLE_API_KEY` (`failed to create model: {cause}`), then
-/// sub-agents, tools/toolsets and callbacks.
-pub(crate) async fn to_llm_agent_config(
+/// The model of an LLM agent: the registry's resolver's, else a [`GeminiModel`] using
+/// `GOOGLE_API_KEY`.
+async fn resolve_model(
     c: &LlmAgentYamlConfig,
     registry: &Registry,
-    ctx: &LoadCtx,
-) -> Result<LlmAgentConfig, ConfigError> {
+) -> Result<Arc<dyn Llm>, ConfigError> {
+    let resolver = registry.inner.read().model_resolver.clone();
+    if let Some(resolver) = resolver {
+        return resolver.resolve(&c.model, &c.name).await;
+    }
+
     if !is_gemini_model(&c.model) {
         return Err(ConfigError::msg(format!(
             "model {} is not supported",
@@ -63,6 +66,31 @@ pub(crate) async fn to_llm_agent_config(
     )
     .await
     .map_err(|e| ConfigError::wrap("failed to create model", ConfigError::other(e)))?;
+    Ok(model)
+}
+
+/// Builds the engine config for an LLM agent: `model {name} is not supported` for a non-Gemini
+/// model, a [`GeminiModel`] using `GOOGLE_API_KEY` (`failed to create model: {cause}`), then
+/// sub-agents, tools/toolsets and callbacks.
+pub(crate) async fn to_llm_agent_config(
+    c: &LlmAgentYamlConfig,
+    registry: &Registry,
+    ctx: &LoadCtx,
+) -> Result<LlmAgentConfig, ConfigError> {
+    let model = resolve_model(c, registry).await?;
+
+    c.check_instruction()?;
+    let instruction_provider = if c.instruction_prompt.is_empty() {
+        None
+    } else {
+        let resolver = registry.inner.read().instruction_resolver.clone();
+        let Some(resolver) = resolver else {
+            return Err(ConfigError::msg(
+                "'instruction_prompt' needs an instruction resolver",
+            ));
+        };
+        Some(resolver.resolve(&c.instruction_prompt)?)
+    };
 
     let sub_agents = resolve_sub_agents(registry, ctx, &c.config_path, &c.sub_agents).await?;
 
@@ -78,6 +106,7 @@ pub(crate) async fn to_llm_agent_config(
         sub_agents,
         model: Some(model),
         instruction: c.instruction.clone(),
+        instruction_provider,
         disallow_transfer_to_peers: c.disallow_transfer_to_peers,
         disallow_transfer_to_parent: c.disallow_transfer_to_parent,
         tools,
@@ -249,7 +278,7 @@ pub(crate) async fn new_llm_agent(
     data: Vec<u8>,
     config_dir: PathBuf,
 ) -> Result<Arc<dyn Agent>, ConfigError> {
-    let mut cfg: LlmAgentYamlConfig = config::unmarshal(&data)
+    let mut cfg: LlmAgentYamlConfig = config::decode(&registry, &data)
         .map_err(|e| ConfigError::wrap("failed to parse LLM agent config", e))?;
 
     if cfg.name.is_empty() {
@@ -276,7 +305,7 @@ pub(crate) async fn new_loop_agent(
     data: Vec<u8>,
     config_dir: PathBuf,
 ) -> Result<Arc<dyn Agent>, ConfigError> {
-    let mut cfg: LoopAgentYamlConfig = config::unmarshal(&data)
+    let mut cfg: LoopAgentYamlConfig = config::decode(&registry, &data)
         .map_err(|e| ConfigError::wrap("failed to parse Loop agent config", e))?;
 
     if cfg.name.is_empty() {
@@ -301,7 +330,7 @@ pub(crate) async fn new_parallel_agent(
     data: Vec<u8>,
     config_dir: PathBuf,
 ) -> Result<Arc<dyn Agent>, ConfigError> {
-    let mut cfg: ParallelAgentYamlConfig = config::unmarshal(&data)
+    let mut cfg: ParallelAgentYamlConfig = config::decode(&registry, &data)
         .map_err(|e| ConfigError::wrap("failed to parse Parallel agent config", e))?;
 
     if cfg.name.is_empty() {
@@ -326,7 +355,7 @@ pub(crate) async fn new_sequential_agent(
     data: Vec<u8>,
     config_dir: PathBuf,
 ) -> Result<Arc<dyn Agent>, ConfigError> {
-    let mut cfg: SequentialAgentYamlConfig = config::unmarshal(&data)
+    let mut cfg: SequentialAgentYamlConfig = config::decode(&registry, &data)
         .map_err(|e| ConfigError::wrap("failed to parse Sequential agent config", e))?;
 
     if cfg.name.is_empty() {
diff --git a/crates/gadk-configurable/src/check.rs b/crates/gadk-configurable/src/check.rs
new file mode 100644
--- /dev/null
+++ b/crates/gadk-configurable/src/check.rs
@@ -0,0 +1,121 @@
+// Copyright 2026 Chris Olson
+//
+// Licensed under the Apache License, Version 2.0 (the "License");
+// you may not use this file except in compliance with the License.
+// You may obtain a copy of the License at
+//
+//     http://www.apache.org/licenses/LICENSE-2.0
+//
+// Unless required by applicable law or agreed to in writing, software
+// distributed under the License is distributed on an "AS IS" BASIS,
+// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
+// See the License for the specific language governing permissions and
+// limitations under the License.
+
+//! [`Registry::check_file`]: checks one file without loading what it refers to.
+
+use std::path::Path;
+
+use gadk_goyaml::{Document, Kind};
+
+use crate::config::{
+    BaseAgentConfig, FunctionNodeYamlConfig, JoinNodeYamlConfig, LlmAgentYamlConfig,
+    LoopAgentYamlConfig, ParallelAgentYamlConfig, SequentialAgentYamlConfig, ToolNodeYamlConfig,
+    WorkflowYamlConfig,
+};
+use crate::{ConfigError, Registry, config, go_abs, read_file};
+
+impl Registry {
+    /// Checks one agent or workflow-node file on its own: every key is known, required keys are
+    /// present, tools are allowed and edges are well formed. Always strict. Sub-agents, models,
+    /// prompts and tools are not loaded, so nothing is contacted. The error names the file.
+    pub fn check_file(&self, path: &Path) -> Result<(), ConfigError> {
+        let abs_path = go_abs(path)?;
+        let data = read_file(&abs_path)?;
+        self.check_data(&data)
+            .map_err(|e| ConfigError::wrap(abs_path.to_string_lossy(), e))
+    }
+
+    fn check_data(&self, data: &[u8]) -> Result<(), ConfigError> {
+        let base: BaseAgentConfig = config::unmarshal(data).map_err(ConfigError::from)?;
+        let name = match base.agent_class.as_str() {
+            "" | "LlmAgent" => {
+                let c: LlmAgentYamlConfig = config::unmarshal_strict(data)?;
+                if c.model.is_empty() {
+                    return Err(ConfigError::msg("'model' is required for LlmAgent"));
+                }
+                c.check_instruction()?;
+                for tool in &c.tools {
+                    self.check_tool_allowed(&tool.name)?;
+                }
+                c.name
+            }
+            "LoopAgent" => config::unmarshal_strict::<LoopAgentYamlConfig>(data)?.name,
+            "ParallelAgent" => config::unmarshal_strict::<ParallelAgentYamlConfig>(data)?.name,
+            "SequentialAgent" => config::unmarshal_strict::<SequentialAgentYamlConfig>(data)?.name,
+            "Workflow" => {
+                let c: WorkflowYamlConfig = config::unmarshal_strict(data)?;
+                for (i, edge) in c.edges.iter().enumerate() {
+                    check_edge(edge).map_err(|e| ConfigError::wrap(format!("edges[{i}]"), e))?;
+                }
+                c.name
+            }
+            "FunctionNode" => {
+                let c: FunctionNodeYamlConfig = config::unmarshal_strict(data)?;
+                if c.func_code.is_empty() {
+                    return Err(ConfigError::msg("'func_code' is required"));
+                }
+                c.name
+            }
+            "JoinNode" => config::unmarshal_strict::<JoinNodeYamlConfig>(data)?.name,
+            "ToolNode" => {
+                let c: ToolNodeYamlConfig = config::unmarshal_strict(data)?;
+                if c.tool_code.is_empty() {
+                    return Err(ConfigError::msg("'tool_code' is required"));
+                }
+                self.check_tool_allowed(&c.tool_code)?;
+                c.name
+            }
+            other => {
+                if !self.inner.read().agent_classes.contains_key(other) {
+                    return Err(ConfigError::msg(format!("invalid agent class '{other}'")));
+                }
+                base.name
+            }
+        };
+        if name.is_empty() {
+            return Err(ConfigError::msg("'name' is required"));
+        }
+        Ok(())
+    }
+}
+
+/// An edge is a list of node names and route maps (route to node name).
+fn check_edge(edge: &Document) -> Result<(), ConfigError> {
+    let root = &edge[edge.root()];
+    if root.kind != Kind::Sequence {
+        return Err(ConfigError::msg("must be a list of nodes"));
+    }
+    let (mut nodes, mut routes) = (0, 0);
+    for &item in &root.content {
+        match edge[item].kind {
+            Kind::Scalar => nodes += 1,
+            Kind::Mapping => {
+                gadk_goyaml::from_node::<std::collections::BTreeMap<String, String>>(
+                    edge,
+                    item,
+                    config::options(),
+                )
+                .map_err(|e| ConfigError::wrap("invalid route map", e))?;
+                routes += 1;
+            }
+            _ => return Err(ConfigError::msg("may hold only node names and route maps")),
+        }
+    }
+    if nodes == 0 || (routes == 0 && nodes < 2) {
+        return Err(ConfigError::msg(
+            "must have at least 2 nodes, or a node and a route map",
+        ));
+    }
+    Ok(())
+}
diff --git a/crates/gadk-configurable/src/config.rs b/crates/gadk-configurable/src/config.rs
--- a/crates/gadk-configurable/src/config.rs
+++ b/crates/gadk-configurable/src/config.rs
@@ -38,6 +38,7 @@ use serde::Deserialize;
 use serde::de::DeserializeOwned;
 
 use crate::govalue::GoMap;
+use crate::{ConfigError, Registry};
 
 /// A reference to a function or callback by registered name.
 #[derive(Clone, Debug, Default, PartialEq, Deserialize)]
@@ -119,6 +120,9 @@ pub struct LlmAgentYamlConfig {
     pub model: String,
     /// The `instruction` key.
     pub instruction: String,
+    /// The `instruction_prompt` key: the name of a prompt that the registry's
+    /// [`InstructionResolver`](crate::InstructionResolver) turns into the instruction.
+    pub instruction_prompt: String,
     /// The `tools` key.
     pub tools: Vec<ToolConfig>,
     /// The `disallow_transfer_to_peers` key.
@@ -209,6 +213,18 @@ pub struct SequentialAgentYamlConfig {
     pub additional_properties: InlineMap,
 }
 
+impl LlmAgentYamlConfig {
+    /// `instruction` and `instruction_prompt` exclude each other.
+    pub(crate) fn check_instruction(&self) -> Result<(), ConfigError> {
+        if !self.instruction.is_empty() && !self.instruction_prompt.is_empty() {
+            return Err(ConfigError::msg(
+                "'instruction' and 'instruction_prompt' cannot both be set",
+            ));
+        }
+        Ok(())
+    }
+}
+
 /// The workflow agent config: the base agent fields plus `edges` and `max_concurrency`.
 #[derive(Clone, Debug, Default, PartialEq, Deserialize)]
 #[serde(default, rename = "gadk_configurable::config::WorkflowYamlConfig")]
@@ -293,7 +309,21 @@ pub const VERBATIM_STRUCTS: [&str; 12] = [
 
 static OPTIONS: LazyLock<Options> = LazyLock::new(|| Options {
     verbatim_structs: VERBATIM_STRUCTS.into_iter().collect(),
     ..Default::default()
+});
+
+static STRICT_OPTIONS: LazyLock<Options> = LazyLock::new(|| Options {
+    strict: true,
+    // Node files name their type in a key that their structs do not hold.
+    ignored_keys: [
+        "gadk_configurable::config::FunctionNodeYamlConfig",
+        "gadk_configurable::config::JoinNodeYamlConfig",
+        "gadk_configurable::config::ToolNodeYamlConfig",
+    ]
+    .into_iter()
+    .map(|node| (node, "agent_class"))
+    .collect(),
+    ..OPTIONS.clone()
 });
 
 /// The gadk-goyaml options for the config structs: [`VERBATIM_STRUCTS`] verbatim, everything
@@ -307,6 +337,23 @@ pub fn unmarshal<T: DeserializeOwned>(data: &[u8]) -> Result<T, gadk_goyaml::Err
     gadk_goyaml::unmarshal(data, options())
 }
 
+/// Decodes a config file's bytes, strictly when `registry` is strict.
+pub(crate) fn decode<T: DeserializeOwned>(
+    registry: &Registry,
+    data: &[u8],
+) -> Result<T, gadk_goyaml::Error> {
+    if registry.inner.read().strict {
+        unmarshal_strict(data)
+    } else {
+        unmarshal(data)
+    }
+}
+
+/// Like [`unmarshal`], but a key no field accepts is an error naming its path.
+pub(crate) fn unmarshal_strict<T: DeserializeOwned>(data: &[u8]) -> Result<T, gadk_goyaml::Error> {
+    gadk_goyaml::unmarshal(data, &STRICT_OPTIONS)
+}
+
 #[cfg(test)]
 #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
 mod tests {
diff --git a/crates/gadk-configurable/src/lib.rs b/crates/gadk-configurable/src/lib.rs
--- a/crates/gadk-configurable/src/lib.rs
+++ b/crates/gadk-configurable/src/lib.rs
@@ -26,10 +26,12 @@
 
 #![forbid(unsafe_code)]
 
+mod check;
 pub mod config;
 pub mod conformance;
 pub mod error;
 pub mod govalue;
+mod resolve;
 
 pub(crate) mod agents;
 pub(crate) mod builtin_tools;
@@ -39,7 +41,7 @@ pub(crate) mod workflow;
 #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
 mod parity_tests;
 
-use std::collections::HashMap;
+use std::collections::{BTreeSet, HashMap};
 use std::io::{self, Read};
 use std::path::{Path, PathBuf};
 use std::sync::Arc;
@@ -63,6 +65,7 @@ use crate::config::BaseAgentConfig;
 pub use error::ConfigError;
 pub use gadk_goyaml::{GoValue, YamlTimestamp};
 pub use govalue::GoMap;
+pub use resolve::{InstructionResolver, ModelResolver};
 
 /// Builds an agent from a config file's bytes and the absolute path of its directory. The
 /// [`Registry`] (a cheap handle) and the [`LoadCtx`] stand for the shared registries and the
@@ -251,6 +254,14 @@ pub(crate) struct Registries {
     /// The environment source for the `LlmAgent` factory (`GOOGLE_API_KEY`) and the Gemini
     /// client it builds: the process environment ([`ProcessEnv`]) unless a test swaps it.
     pub(crate) env: Arc<dyn EnvProvider>,
+    /// See [`RegistryBuilder::model_resolver`].
+    pub(crate) model_resolver: Option<Arc<dyn ModelResolver>>,
+    /// See [`RegistryBuilder::instruction_resolver`].
+    pub(crate) instruction_resolver: Option<Arc<dyn InstructionResolver>>,
+    /// See [`RegistryBuilder::allowed_tools`]; `None` allows every tool.
+    pub(crate) allowed_tools: Option<BTreeSet<String>>,
+    /// See [`RegistryBuilder::strict`].
+    pub(crate) strict: bool,
 }
 
 impl Default for Registries {
@@ -263,10 +274,64 @@ impl Default for Registries {
             node_functions: HashMap::new(),
             nodes: HashMap::new(),
             env: Arc::new(ProcessEnv),
+            model_resolver: None,
+            instruction_resolver: None,
+            allowed_tools: None,
+            strict: false,
         }
     }
 }
 
+/// Builds a [`Registry`] with the built-ins and the settings given.
+#[derive(Default)]
+pub struct RegistryBuilder {
+    model_resolver: Option<Arc<dyn ModelResolver>>,
+    instruction_resolver: Option<Arc<dyn InstructionResolver>>,
+    allowed_tools: Option<BTreeSet<String>>,
+    strict: bool,
+}
+
+impl RegistryBuilder {
+    /// Resolves every `LlmAgent`'s `model` through `resolver` instead of building a Gemini model
+    /// with `GOOGLE_API_KEY`.
+    pub fn model_resolver(mut self, resolver: Arc<dyn ModelResolver>) -> Self {
+        self.model_resolver = Some(resolver);
+        self
+    }
+
+    /// Resolves `instruction_prompt` keys through `resolver`; without one the key is an error.
+    pub fn instruction_resolver(mut self, resolver: Arc<dyn InstructionResolver>) -> Self {
+        self.instruction_resolver = Some(resolver);
+        self
+    }
+
+    /// Allows only the tools and toolsets named: any other name in an agent's `tools` or a
+    /// workflow node's `tool_code` is a load error.
+    pub fn allowed_tools(mut self, names: impl IntoIterator<Item = impl Into<String>>) -> Self {
+        self.allowed_tools = Some(names.into_iter().map(Into::into).collect());
+        self
+    }
+
+    /// Makes an unknown key in any file a load error naming the file and the key's path.
+    pub fn strict(mut self, strict: bool) -> Self {
+        self.strict = strict;
+        self
+    }
+
+    /// The registry.
+    pub fn build(self) -> Registry {
+        let registry = Registry::new();
+        {
+            let mut g = registry.inner.write();
+            g.model_resolver = self.model_resolver;
+            g.instruction_resolver = self.instruction_resolver;
+            g.allowed_tools = self.allowed_tools;
+            g.strict = self.strict;
+        }
+        registry
+    }
+}
+
 /// The configurable-agent loader's shared state as a value: a cheap, clonable handle (clones
 /// share the registries).
 #[derive(Clone)]
@@ -303,6 +368,22 @@ impl Registry {
         registry
     }
 
+    /// A builder for a registry that resolves models and prompts through the caller, limits the
+    /// tools or rejects unknown keys.
+    pub fn builder() -> RegistryBuilder {
+        RegistryBuilder::default()
+    }
+
+    /// `tool '{name}' is not allowed` unless [`RegistryBuilder::allowed_tools`] permits it.
+    pub(crate) fn check_tool_allowed(&self, name: &str) -> Result<(), ConfigError> {
+        match &self.inner.read().allowed_tools {
+            Some(allowed) if !allowed.contains(name) => {
+                Err(ConfigError::msg(format!("tool '{name}' is not allowed")))
+            }
+            _ => Ok(()),
+        }
+    }
+
     /// The agent-class half of [`Registry::new`] (`LlmAgent` … in registration
     /// order); [`Registry::new`] adds the built-in tool and toolset factories.
     pub(crate) fn with_agent_classes() -> Registry {
@@ -432,6 +513,14 @@ impl Registry {
             let base_config: BaseAgentConfig = config::unmarshal(&data)
                 .map_err(|e| ConfigError::wrap("invalid YAML content", e))?;
 
+            // A strict registry names the file in every error, and so does the new
+            // `instruction_prompt` key; other errors keep ADK's text.
+            let name_file = self.inner.read().strict
+                || base_config
+                    .additional_properties
+                    .get("instruction_prompt")
+                    .is_some();
+
             // Default fallback similar to Python's handling
             let agent_class = if base_config.agent_class.is_empty() {
                 "LlmAgent".to_owned()
@@ -449,7 +538,15 @@ impl Registry {
 
             let agent_dir = PathBuf::from(go_path_dir(&abs_path.to_string_lossy()));
             // 4. Delegate creation to the specific factory.
-            factory(self.clone(), ctx.clone(), data, agent_dir).await
+            factory(self.clone(), ctx.clone(), data, agent_dir)
+                .await
+                .map_err(|e| {
+                    if name_file {
+                        ConfigError::wrap(abs_path.to_string_lossy(), e)
+                    } else {
+                        e
+                    }
+                })
         }
         .boxed()
     }
@@ -467,6 +564,7 @@ impl Registry {
         if tool_name.is_empty() {
             return Err(ConfigError::msg("tool name cannot be empty"));
         }
+        self.check_tool_allowed(tool_name)?;
         let entry = self.inner.read().tools.get(tool_name).cloned();
         match entry {
             Some(ToolEntry::Tool(factory)) => {
diff --git a/crates/gadk-configurable/src/resolve.rs b/crates/gadk-configurable/src/resolve.rs
new file mode 100644
--- /dev/null
+++ b/crates/gadk-configurable/src/resolve.rs
@@ -0,0 +1,41 @@
+// Copyright 2026 Chris Olson
+//
+// Licensed under the Apache License, Version 2.0 (the "License");
+// you may not use this file except in compliance with the License.
+// You may obtain a copy of the License at
+//
+//     http://www.apache.org/licenses/LICENSE-2.0
+//
+// Unless required by applicable law or agreed to in writing, software
+// distributed under the License is distributed on an "AS IS" BASIS,
+// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
+// See the License for the specific language governing permissions and
+// limitations under the License.
+
+//! The hooks a caller gives [`Registry::builder`](crate::Registry::builder) to choose an
+//! `LlmAgent`'s model and instruction.
+
+use std::sync::Arc;
+
+use futures::future::BoxFuture;
+use gadk_engine::llm::InstructionProvider;
+use gadk_model::Llm;
+
+use crate::ConfigError;
+
+/// Turns the `model` text of an `LlmAgent` file into a model. With one set, the loader never
+/// checks for a Gemini model name and never reads `GOOGLE_API_KEY`.
+pub trait ModelResolver: Send + Sync {
+    /// The model for `model`, as written in the file of the agent named `agent_name`.
+    fn resolve<'a>(
+        &'a self,
+        model: &'a str,
+        agent_name: &'a str,
+    ) -> BoxFuture<'a, Result<Arc<dyn Llm>, ConfigError>>;
+}
+
+/// Turns the `instruction_prompt` text of an `LlmAgent` file into its instruction.
+pub trait InstructionResolver: Send + Sync {
+    /// The instruction provider for the prompt named `prompt`.
+    fn resolve(&self, prompt: &str) -> Result<InstructionProvider, ConfigError>;
+}
diff --git a/crates/gadk-configurable/src/workflow.rs b/crates/gadk-configurable/src/workflow.rs
--- a/crates/gadk-configurable/src/workflow.rs
+++ b/crates/gadk-configurable/src/workflow.rs
@@ -66,7 +66,7 @@ pub(crate) async fn new_workflow_agent(
     data: Vec<u8>,
     config_dir: PathBuf,
 ) -> Result<Arc<dyn Agent>, ConfigError> {
-    let cfg: WorkflowYamlConfig = config::unmarshal(&data)
+    let cfg: WorkflowYamlConfig = config::decode(&registry, &data)
         .map_err(|e| ConfigError::wrap("failed to unmarshal Workflow config", e))?;
 
     if cfg.name.is_empty() {
@@ -259,7 +259,7 @@ pub(crate) async fn resolve_node_from_yaml(
         .map_err(|e| ConfigError::wrap(format!("failed to parse config {quoted_path}"), e))?;
 
     if base_config.agent_class == "FunctionNode" {
-        let cfg: FunctionNodeYamlConfig = config::unmarshal(&data).map_err(|e| {
+        let cfg: FunctionNodeYamlConfig = config::decode(registry, &data).map_err(|e| {
             ConfigError::wrap(
                 format!("failed to parse FunctionNode config {quoted_path}"),
                 e,
@@ -296,7 +296,7 @@ pub(crate) async fn resolve_node_from_yaml(
     }
 
     if base_config.agent_class == "JoinNode" {
-        let cfg: JoinNodeYamlConfig = config::unmarshal(&data).map_err(|e| {
+        let cfg: JoinNodeYamlConfig = config::decode(registry, &data).map_err(|e| {
             ConfigError::wrap(format!("failed to parse JoinNode config {quoted_path}"), e)
         })?;
 
@@ -308,7 +308,7 @@ pub(crate) async fn resolve_node_from_yaml(
     }
 
     if base_config.agent_class == "ToolNode" {
-        let cfg: ToolNodeYamlConfig = config::unmarshal(&data).map_err(|e| {
+        let cfg: ToolNodeYamlConfig = config::decode(registry, &data).map_err(|e| {
             ConfigError::wrap(format!("failed to parse ToolNode config {quoted_path}"), e)
         })?;
 
````

- [ ] **Step 4: Run the tests**

Run: `cargo test -p gadk-configurable`
Expected: all pass, with 6 in `tests/builder.rs`. No existing test file is modified (R6).

- [ ] **Step 5: Commit**

```bash
cargo fmt --all --check
git add crates/gadk-configurable
git commit -m "feat(configurable): resolve models and prompts through the caller, with a strict mode"
```

### Task 4: Publishable loader, `conformance` feature and façade

**Implements:** R2, R6

**Files:**
- Modify: `crates/gadk-configurable/Cargo.toml`, `crates/gadk-goyaml/Cargo.toml`, `crates/gadk/Cargo.toml`, `Cargo.lock`
- Modify: `crates/gadk-configurable/src/lib.rs`, `crates/gadk-configurable/src/parity_tests/mod.rs`, `crates/gadk-goyaml/src/lib.rs`, `crates/gadk/src/lib.rs`
- Modify: `scripts/check-workspace-deps.py` — `ALLOWED`, `OPTIONAL`; `scripts/check_workspace_deps_test.py`
- Modify: `README.md`, `crates/gadk-configurable/README.md`, `crates/gadk-goyaml/README.md`
- Test: `crates/gadk/tests/configurable_facade.rs`

**Interfaces:**
- Consumes: Task 3's `Registry::builder` and `check_file`.
- Produces: façade feature `configurable` and module `gadk::configurable`; `gadk-configurable` feature `conformance`.

- [ ] **Step 1: Write the failing test**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk/tests/configurable_facade.rs b/crates/gadk/tests/configurable_facade.rs
new file mode 100644
--- /dev/null
+++ b/crates/gadk/tests/configurable_facade.rs
@@ -0,0 +1,26 @@
+// Copyright 2026 Chris Olson
+//
+// Licensed under the Apache License, Version 2.0 (the "License");
+// you may not use this file except in compliance with the License.
+// You may obtain a copy of the License at
+//
+//     http://www.apache.org/licenses/LICENSE-2.0
+//
+// Unless required by applicable law or agreed to in writing, software
+// distributed under the License is distributed on an "AS IS" BASIS,
+// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
+// See the License for the specific language governing permissions and
+// limitations under the License.
+//! Checks the `gadk` facade exposes the YAML loader under the `configurable` feature.
+
+#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
+#![cfg(feature = "configurable")]
+
+#[test]
+fn facade_exposes_the_yaml_loader() {
+    let registry = gadk::configurable::Registry::builder().strict(true).build();
+    let err = registry
+        .check_file(std::path::Path::new("/does/not/exist.yaml"))
+        .unwrap_err();
+    assert!(err.is_not_exist());
+}
````

- [ ] **Step 2: Run it to make sure it fails**

Run: `cargo test -p gadk --features configurable --test configurable_facade`
Expected: error, `gadk` does not have the feature `configurable`.

- [ ] **Step 3: Implement**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/Cargo.lock b/Cargo.lock
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -1275,6 +1275,7 @@ dependencies = [
  "gadk-artifact-gcs",
  "gadk-auth",
  "gadk-bigquery",
+ "gadk-configurable",
  "gadk-decide",
  "gadk-engine",
  "gadk-eval",
diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -128,8 +128,8 @@ The `gadk` crate re-exports the member crates as modules (`gadk::agent`, `gadk::
 | [`gadk-telemetry`](crates/gadk-telemetry/README.md) | OpenTelemetry providers, OTLP and GCP export (Cloud Trace, Cloud Monitoring, Cloud Logging) |
 | [`gadk-agentanalytics`](crates/gadk-agentanalytics/README.md) | BigQuery Agent Analytics plugin |
 | [`gadk-analytics`](crates/gadk-analytics/README.md) | Typed BigQuery queries over the agent-analytics table: usage and cost, sessions, prompt versions, scores, review queues |
-| [`gadk-goyaml`](crates/gadk-goyaml/README.md) | YAML library that reads and writes YAML exactly as ADK does (internal) |
-| [`gadk-configurable`](crates/gadk-configurable/README.md) | YAML agent configs, conformance record/replay, `adkcli` (internal) |
+| [`gadk-goyaml`](crates/gadk-goyaml/README.md) | YAML library that reads and writes YAML exactly as ADK does |
+| [`gadk-configurable`](crates/gadk-configurable/README.md) | Agents and workflows from YAML files; conformance record/replay and `adkcli` (feature `conformance`) |
 | [`gadk-httprr`](crates/gadk-httprr/README.md) | HTTP record/replay for deterministic tests |
 | [`gadk-cloudtrace`](crates/gadk-cloudtrace/README.md) | Cloud Trace v1 read client (list and get traces), used by the console and the eval monitors |
 | [`gadk-bigquery`](crates/gadk-bigquery/README.md) | BigQuery toolset for agents (read-only by default) and its REST client |
diff --git a/crates/gadk-configurable/Cargo.toml b/crates/gadk-configurable/Cargo.toml
--- a/crates/gadk-configurable/Cargo.toml
+++ b/crates/gadk-configurable/Cargo.toml
@@ -1,12 +1,12 @@
 [package]
 name = "gadk-configurable"
+description = "Load gadk agents and workflows from YAML files"
 version.workspace = true
 edition.workspace = true
 rust-version.workspace = true
 license.workspace = true
 repository.workspace = true
-# Internal: the configurable-agent loader, its conformance plugins and `adkcli`.
-publish = false
+keywords.workspace = true
 
 [lints]
 workspace = true
@@ -14,6 +14,23 @@ workspace = true
 [[bin]]
 name = "adkcli"
 path = "src/bin/adkcli.rs"
+required-features = ["conformance"]
+
+[[test]]
+name = "adkcli"
+required-features = ["conformance"]
+
+[[test]]
+name = "plugins_integration"
+required-features = ["conformance"]
+
+[[test]]
+name = "recordings_differential"
+required-features = ["conformance"]
+
+[features]
+# ADK's conformance support (record and replay plugins, functions, callbacks) and `adkcli`.
+conformance = ["dep:gadk-launcher", "dep:schemars", "dep:regex", "dep:base64", "dep:jiff"]
 
 [dependencies]
 gadk-agent = { workspace = true }
@@ -22,7 +39,7 @@ gadk-genai = { workspace = true }
 gadk-model = { workspace = true }
 gadk-gemini = { workspace = true }
 gadk-goyaml = { workspace = true }
-gadk-launcher = { workspace = true }
+gadk-launcher = { workspace = true, optional = true }
 gadk-mcp = { workspace = true }
 gadk-platform = { workspace = true }
 gadk-session = { workspace = true }
@@ -31,11 +48,11 @@ tokio = { workspace = true }
 futures = { workspace = true }
 serde = { workspace = true }
 serde_json = { workspace = true }
-schemars = { workspace = true }
-regex = { workspace = true }
-base64 = { workspace = true }
+schemars = { workspace = true, optional = true }
+regex = { workspace = true, optional = true }
+base64 = { workspace = true, optional = true }
 parking_lot = { workspace = true }
-jiff = { workspace = true }
+jiff = { workspace = true, optional = true }
 
 [dev-dependencies]
 gadk-engine = { workspace = true, features = ["testutil"] }
@@ -43,3 +60,4 @@ tokio = { workspace = true, features = ["test-util"] }
 tempfile = { workspace = true }
 pretty_assertions = { workspace = true }
 reqwest = { workspace = true }
+jiff = { workspace = true }
diff --git a/crates/gadk-configurable/README.md b/crates/gadk-configurable/README.md
--- a/crates/gadk-configurable/README.md
+++ b/crates/gadk-configurable/README.md
@@ -1,11 +1,28 @@
 # gadk-configurable
 
-Internal crate (`publish = false`): YAML-configured agents (the `configurable` loader), the
-conformance support (the record and replay plugins, callbacks, function tools, node function and
-agent loader) and the `adkcli` binary. It exists so gadk can run ADK's cross-language
-conformance cases: record a run into `generated-recordings.yaml` byte-identical to ADK's, and
-replay a recording against a live agent. No other crate depends on it and the `gadk` façade never
-re-exports it.
+Loads gadk agents and workflows from YAML files in ADK's format. The `gadk` façade re-exports it as
+`gadk::configurable` (feature `configurable`).
+
+`Registry::new()` behaves like ADK's loader: Gemini models with `GOOGLE_API_KEY`, and unknown keys
+ignored. `Registry::builder()` changes that:
+
+```rust,ignore
+let registry = Registry::builder()
+    .model_resolver(models)              // any `model` text to any `Llm`
+    .instruction_resolver(prompts)       // enables the `instruction_prompt` key
+    .allowed_tools(["exit_loop"])        // any other tool is an error
+    .strict(true)                        // unknown keys are errors naming the file and key path
+    .build();
+let agent = registry.from_config("agent.yaml".as_ref()).await?;
+```
+
+`Registry::check_file(path)` checks one file on its own, without loading what it refers to. A
+registry caches the agents it loads; use a new one to load changed files.
+
+The `conformance` feature adds the support for ADK's cross-language conformance cases (the record
+and replay plugins, callbacks, function tools, node function and agent loader) and the `adkcli`
+binary: record a run into `generated-recordings.yaml` byte-identical to ADK's, and replay a
+recording against a live agent.
 
 - `Registry` holds the shared registries (agent classes, tool and toolset factories, callbacks,
   node functions, and the agent and node caches); `Registry::new()` registers the built-in set.
@@ -25,7 +42,7 @@ re-exports it.
 ## adkcli
 
 ```
-cargo run -p gadk-configurable --bin adkcli -- [console|web …] [flags]
+cargo run -p gadk-configurable --features conformance --bin adkcli -- [console|web …] [flags]
 ```
 
 Run it from a directory tree of conformance cases: it registers the conformance content, loads
diff --git a/crates/gadk-configurable/src/lib.rs b/crates/gadk-configurable/src/lib.rs
--- a/crates/gadk-configurable/src/lib.rs
+++ b/crates/gadk-configurable/src/lib.rs
@@ -28,6 +28,7 @@
 
 mod check;
 pub mod config;
+#[cfg(feature = "conformance")]
 pub mod conformance;
 pub mod error;
 pub mod govalue;
@@ -54,6 +55,7 @@ use gadk_agent::{
 use gadk_engine::workflow::Node;
 use gadk_genai::Content;
 use gadk_platform::env::{EnvProvider, ProcessEnv};
+#[cfg(any(test, feature = "conformance"))]
 pub(crate) use gadk_platform::go_filepath_rel;
 use gadk_platform::{go_path_clean, go_path_dir, go_path_join, go_quote, safe_subpath};
 use gadk_session::Event;
@@ -675,6 +677,7 @@ pub(crate) fn go_abs(path: &Path) -> Result<PathBuf, ConfigError> {
 /// them, and a `..`-prefixed or absolute result rejected with `<plugin> config error: 'dir' is
 /// not within the allowed base directory`; an absolute-form or relative-path failure is
 /// `invalid path format: {cause}`. Returns the absolute form of `case_dir`.
+#[cfg(feature = "conformance")]
 pub(crate) fn check_within_base_dir(
     allowed_base_dir: &Path,
     case_dir: &str,
diff --git a/crates/gadk-configurable/src/parity_tests/mod.rs b/crates/gadk-configurable/src/parity_tests/mod.rs
--- a/crates/gadk-configurable/src/parity_tests/mod.rs
+++ b/crates/gadk-configurable/src/parity_tests/mod.rs
@@ -23,8 +23,13 @@ mod internal_configurable_configurable_utils;
 mod internal_configurable_configurable_utils_windows;
 mod internal_configurable_configurable_workflow;
 mod internal_configurable_configurable_workflow_ref;
+#[cfg(feature = "conformance")]
 mod internal_configurable_conformance_recordplugin_record_plugin;
+#[cfg(feature = "conformance")]
 mod internal_configurable_conformance_recordplugin_yaml_clean;
+#[cfg(feature = "conformance")]
 mod internal_configurable_conformance_replayplugin_replay_plugin;
+#[cfg(feature = "conformance")]
 mod internal_configurable_conformance_replayplugin_replay_plugin_internal;
+#[cfg(feature = "conformance")]
 mod internal_configurable_conformance_replayplugin_yaml_utils;
diff --git a/crates/gadk-goyaml/Cargo.toml b/crates/gadk-goyaml/Cargo.toml
--- a/crates/gadk-goyaml/Cargo.toml
+++ b/crates/gadk-goyaml/Cargo.toml
@@ -1,11 +1,12 @@
 [package]
 name = "gadk-goyaml"
+description = "YAML library that reads and writes YAML exactly as gopkg.in/yaml.v3 does"
 version.workspace = true
 edition.workspace = true
 rust-version.workspace = true
 license = "Apache-2.0 AND MIT"
 repository.workspace = true
-publish = false
+keywords.workspace = true
 
 [lints]
 workspace = true
diff --git a/crates/gadk-goyaml/README.md b/crates/gadk-goyaml/README.md
--- a/crates/gadk-goyaml/README.md
+++ b/crates/gadk-goyaml/README.md
@@ -1,9 +1,11 @@
 # gadk-goyaml
 
-Internal crate (`publish = false`): a pure-Rust YAML library that reproduces
+A pure-Rust YAML library that reproduces
 [`gopkg.in/yaml.v3`](https://github.com/go-yaml/yaml) v3.0.1 byte for byte, so gadk reads and
-writes YAML exactly as ADK does. Its only dependent is the internal `gadk-configurable`
-(configurable agents and the conformance plugins), and the `gadk` façade never re-exports it.
+writes YAML exactly as ADK does. `gadk-configurable` uses it to load agents. For general use prefer a
+maintained YAML crate: this one follows yaml.v3's rules, not serde's usual ones.
+
+`Options::strict` turns unknown keys into errors that name the key's path.
 
 - Module layout: `yamlh.rs` (token, event and parser/emitter types), `api.rs` (parser and emitter
   construction and handlers), `reader.rs`, `scanner.rs`, `parser.rs`, `emitter.rs` and
diff --git a/crates/gadk-goyaml/src/lib.rs b/crates/gadk-goyaml/src/lib.rs
--- a/crates/gadk-goyaml/src/lib.rs
+++ b/crates/gadk-goyaml/src/lib.rs
@@ -29,7 +29,7 @@
 //! - [`GoValue`]: a dynamically typed YAML value; [`InlineMap`]: a catch-all map for the keys no
 //!   other field matched.
 //!
-//! Internal crate (`publish = false`); the libyaml-derived modules keep libyaml's MIT license.
+//! The libyaml-derived modules keep libyaml's MIT license.
 
 #![forbid(unsafe_code)]
 
diff --git a/crates/gadk/Cargo.toml b/crates/gadk/Cargo.toml
--- a/crates/gadk/Cargo.toml
+++ b/crates/gadk/Cargo.toml
@@ -73,6 +73,9 @@ agentregistry = ["dep:gadk-agentregistry"]
 # redaction, BigQuery REST admin client, Storage Write client, batch processor, GCS offloader);
 # not in `default`.
 agentanalytics = ["dep:gadk-agentanalytics"]
+# Agents and workflows from YAML files (gadk-configurable: the loader, with pluggable models,
+# prompts and tools); not in `default`.
+configurable = ["dep:gadk-configurable"]
 # The BigQuery toolset (gadk-bigquery: list datasets and tables, read their metadata, run SQL with
 # a read-only default); not in `default`.
 bigquery = ["dep:gadk-bigquery"]
@@ -110,6 +113,7 @@ gadk-telemetry = { workspace = true, optional = true }
 gadk-agentregistry = { workspace = true, optional = true }
 gadk-agentanalytics = { workspace = true, optional = true }
 gadk-bigquery = { workspace = true, optional = true }
+gadk-configurable = { workspace = true, optional = true }
 gadk-openapi = { workspace = true, optional = true }
 gadk-prompts = { workspace = true, optional = true }
 gadk-prompts-firestore = { workspace = true, optional = true }
diff --git a/crates/gadk/src/lib.rs b/crates/gadk/src/lib.rs
--- a/crates/gadk/src/lib.rs
+++ b/crates/gadk/src/lib.rs
@@ -68,6 +68,11 @@ pub use gadk_auth as auth;
 /// of `gadk-bigquery`).
 #[cfg(feature = "bigquery")]
 pub use gadk_bigquery as bigquery;
+/// Agents and workflows from YAML files: `Registry::from_config`, and `Registry::builder` to choose
+/// the models, prompts and tools they may use (feature `configurable`, not on by default;
+/// re-export of `gadk-configurable`).
+#[cfg(feature = "configurable")]
+pub use gadk_configurable as configurable;
 /// Typed decisions with probabilities: yes/no, choice and score questions about an input,
 /// answered by sampling Gemini (feature `decide`, not on by default; re-export of
 /// `gadk-decide`).
diff --git a/scripts/check-workspace-deps.py b/scripts/check-workspace-deps.py
--- a/scripts/check-workspace-deps.py
+++ b/scripts/check-workspace-deps.py
@@ -70,11 +70,11 @@
   `package.license` is `Apache-2.0 AND MIT` (LICENSE_OVERRIDES: the yaml.v3 port keeps
   libyaml's MIT license for the libyaml-derived files) instead of the inherited one.
 - 6c-2: `gadk-configurable` (ADK-Go's `internal/configurable`, its conformance plugins and the
-  `adkcli` binary; `publish = false`) depends on exactly `gadk-agent`, `gadk-engine`,
+  `adkcli` binary, both behind its `conformance` feature) depends on exactly `gadk-agent`, `gadk-engine`,
   `gadk-genai`, `gadk-model`, `gadk-gemini`, `gadk-goyaml`, `gadk-launcher`, `gadk-mcp`,
   `gadk-platform`, `gadk-session` and `gadk-tools`; it is the eighth crate that may depend on
-  `gadk-engine` (its tests use the engine's `testutil` feature), and nothing depends on it, the
-  façade included.
+  `gadk-engine` (its tests use the engine's `testutil` feature). Only the façade depends on it (feature
+  `configurable`), and its `gadk-launcher` edge is optional.
 - 7b-1: `gadk-agentanalytics` (ADK-Go's `plugin/agentanalytics` foundations) depends on exactly
   `gadk-genai`, `gadk-model` (REST transport, `gcp-auth`), `gadk-platform` and `gadk-session`
   (the `user:` / `app:` / `temp:` key prefixes); it never depends on `gadk-engine`, and only the
@@ -215,7 +215,7 @@ ALLOWED = {
              "gadk-a2a", "gadk-launcher", "gadk-agentregistry", "gadk-telemetry",
              "gadk-agentanalytics", "gadk-prompts", "gadk-prompts-firestore", "gadk-eval",
              "gadk-bigquery", "gadk-openapi",
-             "gadk-memory-bigquery", "gadk-decide", "gadk-guard"},
+             "gadk-memory-bigquery", "gadk-decide", "gadk-guard", "gadk-configurable"},
 }
 # (crate, dependency) normal edges that must be `optional = true`.
 OPTIONAL = {("gadk-engine", "gadk-gemini"), ("gadk-engine", "gadk-httprr"), ("gadk-a2a", "gadk-server"),
@@ -227,7 +227,8 @@ OPTIONAL = {("gadk-engine", "gadk-gemini"), ("gadk-engine", "gadk-httprr"), ("ga
             ("gadk", "gadk-bigquery"), ("gadk-analytics", "gadk-model"),
             ("gadk", "gadk-openapi"), ("gadk", "gadk-session-firestore"),
             ("gadk", "gadk-memory-bigquery"), ("gadk", "gadk-decide"),
-            ("gadk-eval", "gadk-decide"), ("gadk", "gadk-guard")}
+            ("gadk-eval", "gadk-decide"), ("gadk", "gadk-guard"),
+            ("gadk", "gadk-configurable"), ("gadk-configurable", "gadk-launcher")}
 FACADE = "gadk"  # no crate may dev-depend on the façade
 ENGINE_DEPENDENTS = ("gadk", "gadk-tools", "gadk-server", "gadk-a2a", "gadk-launcher",
                      "gadk-agentregistry", "gadk-telemetry", "gadk-configurable",
diff --git a/scripts/check_workspace_deps_test.py b/scripts/check_workspace_deps_test.py
--- a/scripts/check_workspace_deps_test.py
+++ b/scripts/check_workspace_deps_test.py
@@ -372,8 +372,10 @@ class EdgeTest(unittest.TestCase):
                          {"gadk-agent", "gadk-engine", "gadk-genai", "gadk-model", "gadk-gemini",
                           "gadk-goyaml", "gadk-launcher", "gadk-mcp", "gadk-platform",
                           "gadk-session", "gadk-tools"})
-        # 6c-2: nothing depends on it, the façade included; its tests use the engine's testutil.
-        self.assertEqual([c for c, deps in cwd.ALLOWED.items() if "gadk-configurable" in deps], [])
+        # Only the façade depends on it (feature `configurable`); its tests use the engine's testutil.
+        self.assertEqual([c for c, deps in cwd.ALLOWED.items() if "gadk-configurable" in deps], ["gadk"])
+        self.assertIn(("gadk", "gadk-configurable"), cwd.OPTIONAL)
+        self.assertIn(("gadk-configurable", "gadk-launcher"), cwd.OPTIONAL)
         self.assertIn("gadk-configurable", cwd.ENGINE_DEPENDENTS)
         self.assertNotIn("gadk-configurable", cwd.LICENSE_OVERRIDES)
 
@@ -393,10 +395,11 @@ class EdgeTest(unittest.TestCase):
         errs = cwd.check(self.repo)
         self.assertTrue(any("gadk-configurable -> gadk-server is not allowed" in e for e in errs), errs)
 
-    def test_facade_dependency_on_configurable_is_rejected(self):
-        self.edit("gadk", "[dependencies]\n", "[dependencies]\ngadk-configurable = { workspace = true }\n")
+    def test_facade_dependency_on_configurable_must_be_optional(self):
+        self.edit("gadk", "gadk-configurable = { workspace = true, optional = true }",
+                  "gadk-configurable = { workspace = true }")
         errs = cwd.check(self.repo)
-        self.assertTrue(any("gadk -> gadk-configurable is not allowed" in e for e in errs), errs)
+        self.assertTrue(any("gadk -> gadk-configurable must be optional = true" in e for e in errs), errs)
 
     def test_agentanalytics_edges_are_exactly_agent_engine_genai_model_platform_session(self):
         self.assertEqual(cwd.ALLOWED["gadk-agentanalytics"],
````

- [ ] **Step 4: Run the tests**

Run: `cargo test -p gadk --features configurable --test configurable_facade && cargo test -p gadk-configurable --all-features && cargo test -p gadk-configurable && python3 scripts/check-workspace-deps.py && python3 scripts/check_workspace_deps_test.py && python3 scripts/check-no-chrono.py`
Expected: all exit 0. The three conformance test files run only with `--all-features`.

- [ ] **Step 5: Commit**

```bash
cargo fmt --all --check
git add README.md Cargo.lock crates scripts
git commit -m "feat(gadk): publish the YAML agent loader as gadk::configurable"
```

### Task 5: Evaluator plugins

**Implements:** R33

**Files:**
- Modify: `crates/gadk-eval/src/evaluator.rs` — `Evaluator`, `run_inner`
- Modify: `crates/gadk-eval/src/run.rs` — `run_case_measured`, `drive`, and its callers in tests
- Test: `crates/gadk-eval/tests/evaluator.rs`

**Interfaces:**
- Consumes: `gadk_engine::runner::PluginConfig { plugins: Vec<Plugin>, close_timeout: Duration }`.
- Produces: `Evaluator::plugin_config(self, plugin_config: gadk_engine::runner::PluginConfig) -> Self`.

- [ ] **Step 1: Write the failing test**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk-eval/tests/evaluator.rs b/crates/gadk-eval/tests/evaluator.rs
--- a/crates/gadk-eval/tests/evaluator.rs
+++ b/crates/gadk-eval/tests/evaluator.rs
@@ -23,8 +23,9 @@ use std::time::Duration;
 use futures::StreamExt as _;
 use futures::future::BoxFuture;
 use futures::stream::BoxStream;
-use gadk_agent::Agent;
+use gadk_agent::{Agent, Plugin};
 use gadk_engine::llm::{LlmAgentConfig, agent as llm_agent};
+use gadk_engine::runner::PluginConfig;
 use gadk_engine::testutil::MockModel;
 use gadk_eval::{
     EvalError, EvalSet, Evaluator, JudgeBackend, JudgeOutcome, JudgeRequest, Outcome,
@@ -547,3 +548,30 @@ async fn a_simulated_run_at_the_turn_cap_fails_finished() {
     );
     assert!(!report.all_passed());
 }
+
+#[tokio::test]
+async fn plugins_see_every_run() {
+    let set = EvalSet::from_yaml(TWO_CASES).unwrap();
+    let calls = Arc::new(AtomicUsize::new(0));
+    let seen = calls.clone();
+    let plugin = Plugin::new(gadk_agent::PluginConfig {
+        name: "count".into(),
+        before_model_callback: Some(Arc::new(move |_ctx, req| {
+            seen.fetch_add(1, Ordering::SeqCst);
+            Box::pin(async move { (req, Ok(None)) })
+        })),
+        ..Default::default()
+    });
+    Evaluator::new(judge(&[]))
+        .runs_per_case(2)
+        .plugin_config(PluginConfig {
+            plugins: vec![plugin],
+            ..Default::default()
+        })
+        .run(&set, &[Variant::new("one")], |_| {
+            Ok::<_, String>(agent(always("Within 30 days.", 4)))
+        })
+        .await
+        .unwrap();
+    assert_eq!(calls.load(Ordering::SeqCst), 4);
+}
````

- [ ] **Step 2: Run it to make sure it fails**

Run: `cargo test -p gadk-eval --test evaluator plugins_see_every_run`
Expected: compile error, no method named `plugin_config`.

- [ ] **Step 3: Implement**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk-eval/src/evaluator.rs b/crates/gadk-eval/src/evaluator.rs
--- a/crates/gadk-eval/src/evaluator.rs
+++ b/crates/gadk-eval/src/evaluator.rs
@@ -19,6 +19,7 @@ use std::time::Duration;
 
 use futures::StreamExt as _;
 use gadk_agent::Agent;
+use gadk_engine::runner::PluginConfig;
 use gadk_model::Llm;
 
 use crate::error::EvalError;
@@ -68,6 +69,8 @@ pub struct Evaluator {
     concurrency: usize,
     runs_per_case: u32,
     run_timeout: Duration,
+    /// The plugins of every run's runner, from [`Evaluator::plugin_config`].
+    plugin_config: PluginConfig,
 }
 
 /// Where an [`Evaluator`]'s judge scorers are graded.
@@ -105,6 +108,7 @@ impl Evaluator {
             concurrency: 4,
             runs_per_case: 1,
             run_timeout: Duration::from_secs(120),
+            plugin_config: PluginConfig::default(),
         }
     }
 
@@ -144,6 +148,13 @@ impl Evaluator {
         self
     }
 
+    /// The plugins every run's runner applies (none by default). They see the agent's model and
+    /// tool calls, not the judge's or the user simulator's.
+    pub fn plugin_config(mut self, plugin_config: PluginConfig) -> Self {
+        self.plugin_config = plugin_config;
+        self
+    }
+
     /// Runs every case of `set` `runs_per_case` times against the agent `build` returns for each
     /// variant, and scores each run.
     ///
@@ -220,7 +231,14 @@ impl Evaluator {
                 let case = &set.cases[ci];
                 let (transcript, metrics) = match &agents[vi] {
                     Ok(agent) => {
-                        run_case_measured(agent.clone(), case, timeout, simulator.clone()).await
+                        run_case_measured(
+                            agent.clone(),
+                            case,
+                            timeout,
+                            simulator.clone(),
+                            self.plugin_config.clone(),
+                        )
+                        .await
                     }
                     Err(e) => (
                         RunTranscript {
diff --git a/crates/gadk-eval/src/run.rs b/crates/gadk-eval/src/run.rs
--- a/crates/gadk-eval/src/run.rs
+++ b/crates/gadk-eval/src/run.rs
@@ -60,11 +60,17 @@ pub(crate) async fn run_case_measured(
     case: &EvalCase,
     timeout: Duration,
     simulator: Option<Arc<dyn Llm>>,
+    plugin_config: PluginConfig,
 ) -> (RunTranscript, RunMetrics) {
     let mut t = RunTranscript::default();
     let mut models = BTreeMap::new();
     let start = tokio::time::Instant::now();
-    match tokio::time::timeout(timeout, drive(agent, case, simulator, &mut t, &mut models)).await {
+    match tokio::time::timeout(
+        timeout,
+        drive(agent, case, simulator, plugin_config, &mut t, &mut models),
+    )
+    .await
+    {
         Ok(Ok(())) => {}
         Ok(Err(e)) => t.error = Some(e),
         Err(_) => t.error = Some(format!("run timed out after {timeout:?}")),
@@ -80,6 +86,7 @@ async fn drive(
     agent: Arc<dyn Agent>,
     case: &EvalCase,
     simulator: Option<Arc<dyn Llm>>,
+    plugin_config: PluginConfig,
     t: &mut RunTranscript,
     models: &mut BTreeMap<String, TokenCounts>,
 ) -> Result<(), String> {
@@ -95,7 +102,7 @@ async fn drive(
         session_service: sessions.clone(),
         artifact_service: None,
         memory_service: None,
-        plugin_config: PluginConfig::default(),
+        plugin_config,
         auto_create_session: false,
         platform: Platform::default(),
         compaction: None,
@@ -289,7 +296,9 @@ mod tests {
 
     /// The transcript of [`run_case_measured`].
     async fn run_case(agent: Arc<dyn Agent>, case: &EvalCase, timeout: Duration) -> RunTranscript {
-        run_case_measured(agent, case, timeout, None).await.0
+        run_case_measured(agent, case, timeout, None, PluginConfig::default())
+            .await
+            .0
     }
 
     #[tokio::test]
@@ -453,6 +462,7 @@ mod tests {
             &case(&["hi", "again"], json!({})),
             T,
             None,
+            PluginConfig::default(),
         )
         .await;
         assert_eq!(t.error, None);
@@ -467,6 +477,7 @@ mod tests {
             &case(&["hi"], json!({})),
             Duration::from_millis(50),
             None,
+            PluginConfig::default(),
         )
         .await;
         assert_eq!(t.error.as_deref(), Some("run timed out after 50ms"));
@@ -518,6 +529,7 @@ mod tests {
             &case(&["1", "2", "3", "4", "5"], json!({})),
             T,
             None,
+            PluginConfig::default(),
         )
         .await;
         assert_eq!(t.error, None);
@@ -545,8 +557,14 @@ mod tests {
             model_version: "m-a".into(),
             ..Default::default()
         })]);
-        let (t, m) =
-            run_case_measured(agent(model, "", vec![]), &case(&["hi"], json!({})), T, None).await;
+        let (t, m) = run_case_measured(
+            agent(model, "", vec![]),
+            &case(&["hi"], json!({})),
+            T,
+            None,
+            PluginConfig::default(),
+        )
+        .await;
         assert_eq!(
             t.error.as_deref(),
             Some("turn 1: model error SAFETY: blocked")
@@ -588,6 +606,7 @@ mod tests {
             &simulated(max_turns),
             T,
             Some(simulator),
+            PluginConfig::default(),
         )
         .await
         .0
@@ -729,6 +748,7 @@ mod tests {
             &simulated(5),
             Duration::from_millis(50),
             Some(Arc::new(Hang)),
+            PluginConfig::default(),
         )
         .await;
         assert_eq!(t.error.as_deref(), Some("run timed out after 50ms"));
````

- [ ] **Step 4: Run the tests**

Run: `cargo test -p gadk-eval --all-features`
Expected: all pass; 5 live tests are ignored.

- [ ] **Step 5: Commit**

```bash
cargo fmt --all --check
git add crates/gadk-eval
git commit -m "feat(eval): apply plugins to every run"
```

### Task 6: Shutdown signal and readiness route

**Implements:** R7

**Files:**
- Create: `crates/gadk-server/src/lifecycle.rs`, with its unit test
- Modify: `crates/gadk-server/src/lib.rs`, `crates/gadk-server/Cargo.toml` (tokio feature `signal`)

**Interfaces:**
- Consumes: nothing from earlier tasks.
- Produces: `gadk_server::lifecycle::shutdown_signal() -> impl Future<Output = ()> + Send + 'static`; `gadk_server::lifecycle::Readiness` (`Clone`) with `new() -> Self`, `set_ready(&self, ready: bool)` and `router(&self, path: &str) -> axum::Router`.

- [ ] **Step 1: Add the module with its test**

The test is in the module it covers, so both arrive together. To see it fail first, make the handler always return `(StatusCode::OK, "ready")`, run step 2, then restore it. Task 7 tests `shutdown_signal` in a real process.

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk-server/Cargo.toml b/crates/gadk-server/Cargo.toml
--- a/crates/gadk-server/Cargo.toml
+++ b/crates/gadk-server/Cargo.toml
@@ -37,7 +37,7 @@ reqwest = { workspace = true }
 url = { workspace = true }
 async-trait = { workspace = true }
 futures = { workspace = true }
-tokio = { workspace = true }
+tokio = { workspace = true, features = ["signal"] }
 tokio-util = { workspace = true }
 serde = { workspace = true }
 serde_json = { workspace = true }
diff --git a/crates/gadk-server/src/lib.rs b/crates/gadk-server/src/lib.rs
--- a/crates/gadk-server/src/lib.rs
+++ b/crates/gadk-server/src/lib.rs
@@ -25,6 +25,7 @@
 pub mod agentengine;
 pub mod authn;
 pub mod authz;
+pub mod lifecycle;
 pub mod mux;
 pub mod rest;
 
diff --git a/crates/gadk-server/src/lifecycle.rs b/crates/gadk-server/src/lifecycle.rs
new file mode 100644
--- /dev/null
+++ b/crates/gadk-server/src/lifecycle.rs
@@ -0,0 +1,121 @@
+// Copyright 2026 Chris Olson
+//
+// Licensed under the Apache License, Version 2.0 (the "License");
+// you may not use this file except in compliance with the License.
+// You may obtain a copy of the License at
+//
+//     http://www.apache.org/licenses/LICENSE-2.0
+//
+// Unless required by applicable law or agreed to in writing, software
+// distributed under the License is distributed on an "AS IS" BASIS,
+// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
+// See the License for the specific language governing permissions and
+// limitations under the License.
+
+//! Starting and stopping a server under a process manager such as Kubernetes: a future that
+//! completes when the process is asked to stop, and a readiness route.
+
+use std::sync::Arc;
+use std::sync::atomic::{AtomicBool, Ordering};
+
+use axum::Router;
+use axum::routing::get;
+use http::StatusCode;
+
+/// Completes when the process receives SIGTERM or SIGINT (Ctrl-C only, off Unix).
+///
+/// The handlers are installed by the call, not the first poll, so a signal that arrives in
+/// between is not lost. From then on these signals no longer stop the process by themselves. A
+/// handler that cannot be installed is logged, and its signal keeps its default effect. Must be
+/// called inside a Tokio runtime.
+pub fn shutdown_signal() -> impl Future<Output = ()> + Send + 'static {
+    #[cfg(unix)]
+    {
+        use tokio::signal::unix::{Signal, SignalKind, signal};
+
+        fn install(kind: SignalKind, name: &str) -> Option<Signal> {
+            signal(kind)
+                .inspect_err(|e| tracing::warn!("cannot handle {name}: {e}"))
+                .ok()
+        }
+        async fn wait(s: Option<Signal>) {
+            match s {
+                Some(mut s) => {
+                    s.recv().await;
+                }
+                None => std::future::pending().await,
+            }
+        }
+        let term = install(SignalKind::terminate(), "SIGTERM");
+        let int = install(SignalKind::interrupt(), "SIGINT");
+        async move {
+            tokio::select! {
+                () = wait(term) => {}
+                () = wait(int) => {}
+            }
+        }
+    }
+    #[cfg(not(unix))]
+    async {
+        if let Err(e) = tokio::signal::ctrl_c().await {
+            tracing::warn!("cannot handle Ctrl-C: {e}");
+            std::future::pending::<()>().await;
+        }
+    }
+}
+
+/// Whether the process should be sent traffic; clones share the state. Starts not ready.
+#[derive(Clone, Debug, Default)]
+pub struct Readiness(Arc<AtomicBool>);
+
+impl Readiness {
+    /// A handle that is not ready.
+    pub fn new() -> Self {
+        Self::default()
+    }
+
+    /// Sets the state the route reports.
+    pub fn set_ready(&self, ready: bool) {
+        self.0.store(ready, Ordering::Release);
+    }
+
+    /// A router with one route, `GET path`: 200 `ready`, or 503 `not ready`. Merge it into the
+    /// router you serve, outside authentication. `path` must start with `/`.
+    pub fn router(&self, path: &str) -> Router {
+        let state = self.0.clone();
+        Router::new().route(
+            path,
+            get(move || async move {
+                if state.load(Ordering::Acquire) {
+                    (StatusCode::OK, "ready")
+                } else {
+                    (StatusCode::SERVICE_UNAVAILABLE, "not ready")
+                }
+            }),
+        )
+    }
+}
+
+#[cfg(test)]
+#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
+mod tests {
+    use axum::body::Body;
+    use tower::ServiceExt as _;
+
+    use super::*;
+
+    async fn status(r: &Readiness) -> StatusCode {
+        let req = http::Request::get("/readyz").body(Body::empty()).unwrap();
+        r.router("/readyz").oneshot(req).await.unwrap().status()
+    }
+
+    #[tokio::test]
+    async fn the_route_follows_the_handle() {
+        let r = Readiness::new();
+        assert_eq!(status(&r).await, StatusCode::SERVICE_UNAVAILABLE);
+        r.set_ready(true);
+        assert_eq!(status(&r).await, StatusCode::OK);
+        r.clone().set_ready(false);
+        assert_eq!(status(&r).await, StatusCode::SERVICE_UNAVAILABLE);
+    }
+}
````

- [ ] **Step 2: Run the test**

Run: `cargo test -p gadk-server --lib lifecycle`
Expected: FAIL at the first assertion with the altered handler; PASS, 1 passed, with the code above.

- [ ] **Step 3: Commit**

```bash
cargo fmt --all --check
git add crates/gadk-server
git commit -m "feat(server): add a shutdown signal and a readiness route"
```

### Task 7: The web launcher drains on SIGTERM

**Implements:** R7

**Files:**
- Modify: `crates/gadk-launcher/src/web/mod.rs` — `SubLauncher::run` of `WebLauncher`
- Test: `crates/gadk-launcher/tests/sigterm.rs`

**Interfaces:**
- Consumes: Task 6's `shutdown_signal()`.
- Produces: behavior only.

The hook is in `run`, not `run_in`, so in-process tests install no signal handlers.

- [ ] **Step 1: Write the failing test**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk-launcher/tests/sigterm.rs b/crates/gadk-launcher/tests/sigterm.rs
new file mode 100644
--- /dev/null
+++ b/crates/gadk-launcher/tests/sigterm.rs
@@ -0,0 +1,163 @@
+// Copyright 2026 Chris Olson
+//
+// Licensed under the Apache License, Version 2.0 (the "License");
+// you may not use this file except in compliance with the License.
+// You may obtain a copy of the License at
+//
+//     http://www.apache.org/licenses/LICENSE-2.0
+//
+// Unless required by applicable law or agreed to in writing, software
+// distributed under the License is distributed on an "AS IS" BASIS,
+// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
+// See the License for the specific language governing permissions and
+// limitations under the License.
+#![cfg(all(unix, feature = "full"))]
+#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
+
+//! The web launcher drains on SIGTERM. The server runs in a child process: this test binary,
+//! started again to run only [`child_server`].
+
+use std::any::Any;
+use std::process::{Child, Command, Stdio};
+use std::sync::Arc;
+use std::time::Duration;
+
+use futures::StreamExt as _;
+use futures::stream::BoxStream;
+use gadk_agent::SingleLoader;
+use gadk_engine::llm::{LlmAgentConfig, agent as llm_agent};
+use gadk_genai::{Content, ROLE_MODEL};
+use gadk_launcher::{CancellationToken, Config, Launcher, full};
+use gadk_model::{Llm, LlmRequest, LlmResponse, ModelError};
+use serde_json::json;
+
+const PORT: &str = "GADK_SIGTERM_TEST_PORT";
+
+/// Answers after two seconds.
+struct Slow;
+
+impl Llm for Slow {
+    fn name(&self) -> &str {
+        "slow"
+    }
+
+    fn generate_content(
+        &self,
+        _req: LlmRequest,
+        _stream: bool,
+    ) -> BoxStream<'static, Result<LlmResponse, ModelError>> {
+        futures::stream::once(async {
+            tokio::time::sleep(Duration::from_secs(2)).await;
+            Ok(LlmResponse {
+                content: Some(Content::from_text("finished", ROLE_MODEL)),
+                ..Default::default()
+            })
+        })
+        .boxed()
+    }
+
+    fn as_any(&self) -> &dyn Any {
+        self
+    }
+}
+
+/// Not a test by itself: the server process of [`sigterm_lets_an_open_request_finish`].
+#[tokio::test]
+async fn child_server() {
+    let Ok(port) = std::env::var(PORT) else {
+        return;
+    };
+    let agent = llm_agent::new(LlmAgentConfig {
+        name: "app".into(),
+        model: Some(Arc::new(Slow)),
+        ..Default::default()
+    })
+    .unwrap();
+    let args = ["web", "-port", &port, "api"].map(str::to_owned).to_vec();
+    full::new()
+        .execute(
+            CancellationToken::new(),
+            Config::new(Arc::new(SingleLoader::new(agent))),
+            args,
+        )
+        .await
+        .unwrap();
+}
+
+/// Kills the child if the test fails before it exits.
+struct Guard(Child);
+
+impl Drop for Guard {
+    fn drop(&mut self) {
+        let _ = self.0.kill();
+        let _ = self.0.wait();
+    }
+}
+
+#[tokio::test]
+async fn sigterm_lets_an_open_request_finish() {
+    let port = std::net::TcpListener::bind("127.0.0.1:0")
+        .unwrap()
+        .local_addr()
+        .unwrap()
+        .port();
+    let mut child = Guard(
+        Command::new(std::env::current_exe().unwrap())
+            .args(["--exact", "child_server"])
+            .env(PORT, port.to_string())
+            .stdout(Stdio::null())
+            .stderr(Stdio::null())
+            .spawn()
+            .unwrap(),
+    );
+    let base = format!("http://127.0.0.1:{port}");
+    let http = reqwest::Client::new();
+    let mut up = false;
+    for _ in 0..200 {
+        if http.get(format!("{base}/health")).send().await.is_ok() {
+            up = true;
+            break;
+        }
+        tokio::time::sleep(Duration::from_millis(50)).await;
+    }
+    assert!(up, "the server did not start");
+    let session = http
+        .post(format!("{base}/api/apps/app/users/u/sessions/s"))
+        .send()
+        .await
+        .unwrap();
+    assert!(session.status().is_success(), "{}", session.status());
+
+    let run = tokio::spawn(
+        http.post(format!("{base}/api/run"))
+            .header("content-type", "application/json")
+            .body(
+                json!({
+                    "appName": "app", "userId": "u", "sessionId": "s",
+                    "newMessage": {"role": "user", "parts": [{"text": "hi"}]},
+                })
+                .to_string(),
+            )
+            .send(),
+    );
+    tokio::time::sleep(Duration::from_millis(500)).await;
+    assert!(!run.is_finished(), "the request must still be open");
+    let killed = Command::new("kill")
+        .args(["-TERM", &child.0.id().to_string()])
+        .status()
+        .unwrap();
+    assert!(killed.success());
+
+    let response = run.await.unwrap().unwrap();
+    assert_eq!(response.status(), 200);
+    assert!(response.text().await.unwrap().contains("finished"));
+    let mut status = None;
+    for _ in 0..200 {
+        status = child.0.try_wait().unwrap();
+        if status.is_some() {
+            break;
+        }
+        tokio::time::sleep(Duration::from_millis(50)).await;
+    }
+    assert!(status.expect("the server exits").success());
+}
````

- [ ] **Step 2: Run it to make sure it fails**

Run: `cargo test -p gadk-launcher --test sigterm`
Expected: `sigterm_lets_an_open_request_finish` FAILS: the server dies at once, so the open request returns a connection error.

- [ ] **Step 3: Implement**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/crates/gadk-launcher/src/web/mod.rs b/crates/gadk-launcher/src/web/mod.rs
--- a/crates/gadk-launcher/src/web/mod.rs
+++ b/crates/gadk-launcher/src/web/mod.rs
@@ -434,10 +434,22 @@ impl SubLauncher for WebLauncher {
         "starts web server with additional sub-servers specified by sublaunchers".to_owned()
     }
 
-    /// Serves until `cancel` is cancelled.
+    /// Serves until `cancel` is cancelled or the process receives SIGTERM or SIGINT, then drains.
     async fn run(&self, cancel: CancellationToken, config: Config) -> Result<(), Error> {
-        self.run_in(cancel, config, telemetry::Globals::process())
-            .await
+        let stop = cancel.child_token();
+        let signal = gadk_server::lifecycle::shutdown_signal();
+        let on_signal = tokio::spawn({
+            let stop = stop.clone();
+            async move {
+                signal.await;
+                stop.cancel();
+            }
+        });
+        let result = self
+            .run_in(stop, config, telemetry::Globals::process())
+            .await;
+        on_signal.abort();
+        result
     }
 }
 
````

- [ ] **Step 4: Run the tests**

Run: `cargo test -p gadk-launcher --all-features`
Expected: all pass, including the byte-for-byte shutdown log tests, which use the caller's token.

- [ ] **Step 5: Commit**

```bash
cargo fmt --all --check
git add crates/gadk-launcher
git commit -m "feat(launcher): drain the web server on SIGTERM and SIGINT"
```

### Task 8: Changelog and phase gate

**Implements:** R2

**Files:**
- Modify: `CHANGELOG.md` — `[Unreleased]`

**Interfaces:**
- Consumes: Tasks 1 to 7.
- Produces: a commit SHA on `feat/agent-platform-support` that phase 3 pins until 0.6.1 is published.

- [ ] **Step 1: Add the changelog entries**

Save this as `step.patch` outside the repository and run `git apply step.patch`.

````diff
diff --git a/CHANGELOG.md b/CHANGELOG.md
--- a/CHANGELOG.md
+++ b/CHANGELOG.md
@@ -7,6 +7,25 @@ the public API.
 
 ## [Unreleased]
 
+### Added
+
+- `gadk-configurable` and `gadk-goyaml` are now published, and the façade re-exports the YAML agent
+  loader as `gadk::configurable` (feature `configurable`). Conformance support and `adkcli` need the
+  new `conformance` feature.
+- `gadk-configurable`: `Registry::builder()` takes a `ModelResolver`, an `InstructionResolver` for the
+  new `instruction_prompt` key of an `LlmAgent`, the set of allowed tools, and a strict mode in which
+  an unknown key is an error naming the file and the key's path. `Registry::check_file` checks one
+  file without loading what it refers to.
+- `gadk-goyaml`: `Options::strict` and `Options::ignored_keys`.
+- `gadk-server`: `lifecycle::shutdown_signal()` completes on SIGTERM or SIGINT, and
+  `lifecycle::Readiness` serves a readiness route.
+- `gadk-eval`: `Evaluator::plugin_config` applies plugins to every run.
+
+### Changed
+
+- `gadk-launcher`: the web launcher drains on SIGTERM and SIGINT, as it does when its token is
+  cancelled. Before, either signal stopped the process at once.
+
 ### Fixed
 
 - `gadk-prompts`: `FileStore` skips files and directories whose name starts with `.`. In a Kubernetes
````

- [ ] **Step 2: Run the full gate**

These are CI's checks plus the publish check. They do not depend on each other; run them in parallel, with a separate `CARGO_TARGET_DIR` for each cargo command, and `-j` set so that together they use no more than the machine's cores.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo deny check
for s in check-workspace-deps check-no-chrono check-go-refs; do python3 "scripts/$s.py"; done
python3 scripts/gen-console-client.py --check
for t in scripts/*_test.py; do python3 "$t"; done
cargo tree -p gadk --features configurable | grep gadk-configurable
test -z "$(cargo tree -e normal -p gadk-configurable | grep gadk-launcher)"
```

Expected: every command exits 0.

- [ ] **Step 3: Commit, then check that every crate can be published**

`--dry-run` builds each package and uploads nothing.

```bash
git add CHANGELOG.md
git commit -m "docs: changelog for the YAML loader, lifecycle and evaluator plugins"
cargo publish --dry-run --workspace
```

Expected: exits 0.

- [ ] **Step 4: Hand over to the owner**

Do not push, merge, tag or publish. Report the branch name and commit SHA, and that the owner's release steps are: merge `feat/agent-platform-support` to `main`, set the version to 0.6.1, and publish with the two new crates included.
