//! `runner serve` with one fixed token instead of Google's sign-in, for `scripts/delivery-test.sh`.
//! It is never released: the image is built from the package `runner` alone.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use gadk_server::authn::{AuthnError, Caller, custom};
use runtime::Error;
use runtime::commands::{load_team, print_note, serve_authenticated};
use runtime::tools::EndpointKind;

/// The arguments that the pods give to `runner`.
#[derive(Parser)]
enum Command {
    Serve {
        #[arg(long)]
        agent: PathBuf,
        #[arg(long)]
        models: PathBuf,
        #[arg(long)]
        tools: PathBuf,
        #[arg(long)]
        platform: PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    match serve(Command::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            print_note(&e);
            ExitCode::from(e.exit_code())
        }
    }
}

async fn serve(command: Command) -> Result<(), Error> {
    let Command::Serve {
        agent,
        models,
        tools,
        platform,
    } = command;
    let team = load_team(&models, &tools)?;
    let authenticator = custom(|request| {
        let token = request.headers.get("authorization");
        let is_known = token.is_some_and(|t| t.as_bytes() == b"Bearer test-only");
        async move {
            if !is_known {
                return Err(AuthnError::Unauthenticated(None));
            }
            Ok(Some(Caller {
                user_id: "test".to_owned(),
                claims: None,
            }))
        }
    });
    serve_authenticated(&team, &agent, EndpointKind::Live, &platform, authenticator).await
}
