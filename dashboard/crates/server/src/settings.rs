//! What the program is started with: its arguments.

use std::net::SocketAddr;
use std::path::PathBuf;

use dash_store::Limits;

/// The words of `--help`, and of an argument that does not read.
const HELP: &str = "\
router-dashboard [--router [<name>=]<url>]... [--listen <address>]
                 [--rpc <url>] [--data <folder>|none] [--disk <GiB>]
                 [--memory <GiB>] [--cpu <cores>] [--public <address>]

  --router   a router's events: the address its `listen.events` is set to,
             as http://127.0.0.1:9105. Given again for another router, each
             under a name of its own (main=http://...); a lone one is `router`
  --listen   where the dashboard answers, 127.0.0.1:4800 unless said
  --rpc      a node to read the tokens' names from, each once, as
             https://api.mainnet-beta.solana.com; with none, tokens show as
             addresses. One whose address holds a key is better given in
             ROUTER_DASHBOARD_RPC
  --data     the folder of the rows, one for each dashboard that runs:
             ~/.local/share/router-dashboard unless said ($XDG_DATA_HOME is
             read); `none` keeps the newest rows while it runs, in half as
             much memory more, and no file on the disk
  --disk     the most the folder takes, 10 unless said: past it the oldest
             rows go
  --memory   the most it all takes, 1 unless said (0.5 at least): three
             eighths for each of the two queries that run at once
  --cpu      the most cores a query takes, 1 unless said. Queries run when
             nothing else on the machine does: a router beside them goes first
  --public   the address people open, where a server of yours asks them who
             they are and hands their requests on to this one, as
             https://site.example: its pages are then answered too";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub listen: SocketAddr,
    /// Each router's name and the address of its events.
    pub routers: Vec<(String, String)>,
    /// The node the tokens' names are read from.
    pub rpc: Option<String>,
    /// Where people open it behind another server: a scheme, a name and a
    /// port, as a browser says an origin.
    pub public: Option<String>,
    /// The most bytes of memory it all takes: `limits` has the store's part.
    pub memory: usize,
    pub limits: Limits,
    /// The program a query's process is: this one, that calls
    /// [`main`](crate::main).
    pub program: PathBuf,
}

/// Where the rows are unless said.
fn folder() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let data = data.filter(|d| d.is_absolute());
    let data = data.or_else(|| Some(std::env::home_dir()?.join(".local/share")))?;
    Some(data.join("router-dashboard"))
}

/// This program: on Linux the one that runs, whatever is by now at its path.
fn program() -> PathBuf {
    if cfg!(target_os = "linux") {
        return PathBuf::from("/proc/self/exe");
    }
    std::env::current_exe().unwrap_or_default()
}

/// Bytes of a number of GiB, `least` or more.
fn bytes(argument: &str, value: &str, least: f64) -> Result<u64, String> {
    match value.parse::<f64>() {
        Ok(n) if n >= least && n.is_finite() => Ok((n * f64::from(1 << 30)) as u64),
        _ => Err(format!(
            "{argument} {value}: not a number of GiB, {least} or more\n\n{HELP}"
        )),
    }
}

/// The origin of an address, as a browser says it: small letters, no path,
/// and no port where it is the scheme's own.
fn origin(address: &str) -> Option<String> {
    let (scheme, rest) = address.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let own = match scheme.as_str() {
        "https" => ":443",
        "http" => ":80",
        _ => return None,
    };
    let place = rest.split('/').next()?.to_ascii_lowercase();
    let place = place.strip_suffix(own).unwrap_or(&place);
    (!place.is_empty() && !place.contains('@')).then(|| format!("{scheme}://{place}"))
}

impl Settings {
    pub fn read(arguments: impl IntoIterator<Item = String>) -> Result<Settings, String> {
        let mut settings = Settings {
            listen: SocketAddr::from(([127, 0, 0, 1], 4800)),
            routers: Vec::new(),
            rpc: std::env::var("ROUTER_DASHBOARD_RPC").ok(),
            public: None,
            memory: 1 << 30,
            limits: Limits {
                folder: folder(),
                ..Limits::default()
            },
            program: program(),
        };
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let mut value = || {
                let value = arguments.next();
                value.ok_or_else(|| format!("{argument} says nothing\n\n{HELP}"))
            };
            match argument.as_str() {
                "--router" => {
                    let value = value()?;
                    let (name, url) = match value.split_once('=') {
                        Some((name, url)) if !name.contains(':') => (name, url),
                        _ => ("router", value.as_str()),
                    };
                    if !url.starts_with("http://") {
                        return Err(format!(
                            "--router {value}: not an http:// address\n\n{HELP}"
                        ));
                    }
                    if settings.routers.iter().any(|(n, _)| n == name) {
                        return Err(format!("two routers are named `{name}`\n\n{HELP}"));
                    }
                    settings.routers.push((name.to_string(), url.to_string()));
                }
                "--listen" => {
                    let value = value()?;
                    settings.listen = value.parse().map_err(|_| {
                        format!("--listen {value}: not an address and a port\n\n{HELP}")
                    })?;
                }
                "--rpc" => settings.rpc = Some(value()?),
                "--public" => {
                    let value = value()?;
                    settings.public = Some(origin(&value).ok_or_else(|| {
                        format!("--public {value}: not an https:// address\n\n{HELP}")
                    })?);
                }
                "--data" => {
                    let value = value()?;
                    settings.limits.folder = match value.as_str() {
                        "none" => None,
                        folder => {
                            let whole = std::path::absolute(folder);
                            Some(whole.map_err(|e| format!("--data {value}: {e}"))?)
                        }
                    };
                }
                "--disk" => settings.limits.disk = bytes(&argument, &value()?, 0.25)?,
                "--memory" => {
                    let bytes = bytes(&argument, &value()?, 0.5)?;
                    settings.memory = usize::try_from(bytes).unwrap_or(usize::MAX);
                }
                "--cpu" => {
                    let value = value()?;
                    let cores = value.parse().ok().filter(|n| (1..=1_024).contains(n));
                    settings.limits.cores = cores.ok_or_else(|| {
                        format!("--cpu {value}: not a number of cores, 1 or more\n\n{HELP}")
                    })?;
                }
                _ => return Err(HELP.to_string()),
            }
        }
        // It asks nobody who they are: from another machine, by SSH.
        if !settings.listen.ip().is_loopback() {
            return Err(format!(
                "--listen {}: the dashboard answers this machine alone (127.0.0.1); from another, \
                 ssh -L 4800:127.0.0.1:4800 <this machine>",
                settings.listen
            ));
        }
        settings.limits.memory = settings.memory / 4;
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Settings, String> {
        Settings::read(line.split_whitespace().map(str::to_string))
    }

    #[test]
    fn routers_are_named_and_the_address_is_this_machine() {
        let s = read("--router http://a:1 --router b=http://b:2/?x=1").expect("reads");
        let names: Vec<&str> = s.routers.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["router", "b"]);
        assert_eq!(s.routers[1].1, "http://b:2/?x=1");
        assert!(read("--router a=http://a:1 --router a=http://b:1").is_err());
        assert!(read("--router ftp://a").is_err());
        assert!(read("--listen 0.0.0.0:4800").is_err());
        assert!(read("--listen").is_err());
        let public = |line: &str| read(line).map(|s| s.public.expect("said"));
        let said = Ok("https://site.example".to_string());
        assert_eq!(public("--public https://Site.example:443/router/"), said);
        let port = Ok("http://site.example:8080".to_string());
        assert_eq!(public("--public http://site.example:8080"), port);
        assert!(read("--public site.example").is_err());
    }

    #[test]
    fn what_it_may_take_is_said_in_gib() {
        let s = read("--data none --disk 0.5 --memory 2").expect("reads");
        assert_eq!(
            (s.limits.folder, s.limits.disk, s.memory, s.limits.memory),
            (None, 512 << 20, 2 << 30, 512 << 20)
        );
        let kept = read("--data some/place").expect("reads").limits.folder;
        assert!(kept.is_some_and(|f| f.is_absolute() && f.ends_with("some/place")));
        assert!(read("--memory 0.25").is_err());
        assert!(read("--disk lots").is_err());
        assert_eq!(read("").expect("reads").limits.cores, 1);
        assert_eq!(read("--cpu 3").expect("reads").limits.cores, 3);
        assert!(read("--cpu 0").is_err() && read("--cpu all").is_err());
    }
}
