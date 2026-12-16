use opentool_rust::{CliArguments, StandardCliArgs};
use opentool_server_word::{WordTool, Workspace, router_with_config};
use std::{collections::HashMap, net::IpAddr, path::PathBuf};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = CliArguments::from_env().parse()?;
    let environment = std::env::vars().collect::<HashMap<_, _>>();
    let options = runtime_options(parsed.standard, &environment).map_err(std::io::Error::other)?;
    let workspace = workspace_path(std::env::var("OPENTOOL_WORKSPACE").ok().as_deref());
    if !options
        .host
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
        && options.api_keys.is_empty()
    {
        return Err("an OpenTool API key is required for non-loopback binds".into());
    }
    let workspace = Workspace::new(workspace)?;
    let app = router_with_config(WordTool::new(workspace), options.tag, options.api_keys);
    let listener = tokio::net::TcpListener::bind((options.host.as_str(), options.port)).await?;
    let addr = listener.local_addr()?;
    eprintln!("OpenTool Word Server listening on http://{addr}/opentool (workspace restricted)");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

struct RuntimeOptions {
    host: String,
    port: u16,
    tag: String,
    api_keys: Vec<String>,
}

fn runtime_options(
    cli: StandardCliArgs,
    environment: &HashMap<String, String>,
) -> Result<RuntimeOptions, String> {
    let env_value = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| environment.get(*name))
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
    };

    let host = cli
        .host
        .filter(|value| !value.trim().is_empty())
        .or_else(|| env_value(&["OPENTOOL_HOST", "OPENTOOL_SERVER_HOST"]).map(str::to_owned))
        .unwrap_or_else(|| "127.0.0.1".to_owned());
    let port = match cli.port {
        Some(port) => port,
        None => env_value(&["OPENTOOL_PORT", "OPENTOOL_SERVER_PORT"])
            .map(str::parse::<u16>)
            .transpose()
            .map_err(|error| format!("invalid OpenTool port: {error}"))?
            .unwrap_or(8741),
    };
    if port == 0 {
        return Err("OpenTool port must be between 1 and 65535".into());
    }

    let mut api_keys = cli
        .api_keys
        .into_iter()
        .map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty())
        .collect::<Vec<_>>();
    if api_keys.is_empty() {
        for name in ["OPENTOOL_API_KEYS", "OPENTOOL_API_KEY"] {
            if let Some(value) = environment.get(name) {
                api_keys.extend(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|key| !key.is_empty())
                        .map(str::to_owned),
                );
            }
        }
    }

    let tag = cli
        .tag
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());

    Ok(RuntimeOptions {
        host,
        port,
        tag,
        api_keys,
    })
}

fn workspace_path(configured: Option<&str>) -> PathBuf {
    configured
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("workspace"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentool_rust::CliArguments;

    #[test]
    fn daemon_cli_values_override_environment_defaults() {
        let parsed = CliArguments::new([
            "--opentoolServerTag=0.1.0",
            "--opentoolServerHost",
            "127.0.0.1",
            "--opentoolServerPort",
            "19010",
            "--opentoolServerApiKeys",
            "daemon-secret,secondary-secret",
        ])
        .parse()
        .unwrap();
        let environment = HashMap::from([
            ("OPENTOOL_PORT".to_owned(), "8741".to_owned()),
            ("OPENTOOL_API_KEY".to_owned(), "local-secret".to_owned()),
        ]);

        let options = runtime_options(parsed.standard, &environment).unwrap();
        assert_eq!(options.host, "127.0.0.1");
        assert_eq!(options.port, 19010);
        assert_eq!(options.tag, "0.1.0");
        assert_eq!(options.api_keys, ["daemon-secret", "secondary-secret"]);
    }

    #[test]
    fn workspace_defaults_to_a_subdirectory_of_the_working_directory() {
        assert_eq!(workspace_path(None), PathBuf::from("workspace"));
        assert_eq!(workspace_path(Some("")), PathBuf::from("workspace"));
        assert_eq!(
            workspace_path(Some("./documents")),
            PathBuf::from("./documents")
        );
    }
}
