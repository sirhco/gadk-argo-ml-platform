//! `lab run`.

use std::io::Write as _;

use runtime::Error;
use runtime::chat::Chat;
use runtime::commands::{Reader, print_note, print_result};
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _};

/// Sends each line of `input` to the agent, until the end of input or until nobody reads the
/// answers. For a person, a failed message is not the end; piped lines stop at the first one.
pub async fn talk(
    chat: &Chat,
    input: impl AsyncBufRead + Unpin,
    interactive: bool,
) -> Result<(), Error> {
    let mut lines = input.lines();
    loop {
        if interactive {
            // Not a result, so not on stdout.
            let _ = write!(std::io::stderr(), "> ");
        }
        let Some(line) = lines.next_line().await.map_err(Error::runtime)? else {
            return Ok(());
        };
        if line.trim().is_empty() {
            continue;
        }
        match chat.send(&line).await {
            Ok(reply) => {
                if print_result(reply)? == Reader::Gone {
                    return Ok(());
                }
            }
            Err(e) if interactive => print_note(e),
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use runtime::agent::{AgentBundle, LoadOptions};
    use runtime::commands::load_team;
    use runtime::tools::EndpointKind;

    use super::*;

    #[tokio::test]
    async fn only_a_person_goes_on_after_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let write = |name: &str, text: &str| std::fs::write(p.join(name), text).unwrap();
        write(
            "models.yaml",
            "models: {m: {provider: fake, model: f, replies: [{error: {code: 400}}, {text: ok}]}}\n",
        );
        write("tools.yaml", "tools: {}\n");
        write("agent.yaml", "name: bot\nmodel: m\ninstruction: Hi.\n");
        for (interactive, ok, calls) in [(true, true, 3), (false, false, 1)] {
            let team = load_team(&p.join("models.yaml"), &p.join("tools.yaml")).unwrap();
            let options = LoadOptions::new(EndpointKind::Test);
            let bundle = AgentBundle::load(p, &team, &options).await.unwrap();
            let chat = Chat::new(&bundle).unwrap();
            let done = talk(&chat, &b"a\n\nb\nc\n"[..], interactive).await;
            assert_eq!(done.is_ok(), ok);
            assert_eq!(team.models.fake("m").unwrap().calls(), calls);
        }
    }
}
