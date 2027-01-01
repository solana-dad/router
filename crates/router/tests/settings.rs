//! The settings: their defaults, what stops the start, what is printed,
//! and their page and example file, held to the keys.

use std::path::Path;

use dad_budget::GIB;
use dad_router::settings::{variable, Place, KEYS, SETTINGS_FILE};
use dad_router::{Settings, SettingsError};

const NO_ENV: [(&str, &str); 0] = [];

fn read(text: &str) -> Result<Settings, SettingsError> {
    Settings::read(text, NO_ENV)
}

fn with_env(text: &str, env: &[(&str, &str)]) -> Result<Settings, SettingsError> {
    Settings::read(text, env.iter().copied())
}

/// A value each key refuses.
fn bad(section: &str, key: &str) -> &'static str {
    match (section, key) {
        ("feed", "kind") => "Yellow Stone",
        ("feed", "url" | "standby_url") | ("rpc", "url") => "solana.dad",
        ("feed", "token" | "standby_token") | ("rpc", "token") => "a key",
        ("ticket", "secret") => "short",
        ("profile", "venues" | "exclude_venues" | "experimental") => "KitVaults,,KitWalk",
        ("profile", "mints") | ("route", "hubs") => "not-an-address",
        ("state", "dir") => "",
        ("swap", "program") | ("build", "tip_account") => "0x01",
        ("swap", "accept_builds") | ("verify", "accept") => "abcd",
        ("memory", "max_gb") => "0.5",
        ("snapshot", "max_gb") | ("directory", "max_gb") => "0",
        ("listen", _) => "localhost",
        ("route", "max_steps") => "5",
        ("guard", "fee_bps" | "impact_bps") => "10001",
        ("route", "split")
        | ("build", "read_wallet")
        | ("selfcheck", "stop_on_red")
        | ("verify", "own_proof") => "maybe",
        _ => "-1",
    }
}

#[test]
fn nothing_said_is_every_default_and_each_default_reads_as_itself() {
    let defaults = read("").expect("no file");
    assert_eq!(defaults, Settings::default());
    let mut file = String::new();
    let mut section = "";
    for k in KEYS {
        assert_eq!(defaults.shown(&k), k.default, "{}.{}", k.section, k.key);
        if k.section != section {
            section = k.section;
            file.push_str(&format!("[{section}]\n"));
        }
        file.push_str(&format!("{} = {}\n", k.key, k.default));
    }
    assert_eq!(read(&file).expect("every default"), defaults);
    assert_eq!(defaults.feed.url.as_str(), "https://grpc.solana.dad");
    assert_eq!(defaults.rpc.url.as_str(), "https://solana.dad");
}

/// A bad value never falls back to the default. Each key,
/// in the file and in its variable, stops the start, named, with the value.
#[test]
fn a_bad_value_of_any_key_stops_the_start_named() {
    for k in KEYS {
        let value = bad(k.section, k.key);
        let name = format!("{}.{}", k.section, k.key);
        let text = format!("# a comment\n[{}]\n{} = {value}\n", k.section, k.key);
        // `state.dir` and `verify.accept_file` are paths, which may be
        // unset: with nothing after `=` they are, any other text is one,
        // and their bad value is a key set twice.
        let path = name == "state.dir" || name == "verify.accept_file";
        let text = if path {
            format!("[{0}]\n{1} = /var/lib\n{1} = /var/lib\n", k.section, k.key)
        } else {
            text
        };
        let e = read(&text).expect_err(&name);
        assert_eq!(e.key.as_deref(), Some(name.as_str()), "{e}");
        assert_eq!(e.from, Place::Line(3), "{e}");
        assert!(e.to_string().contains(&name), "{e}");
        assert!(e.to_string().ends_with("the router does not start"), "{e}");
        if path {
            continue;
        }
        let var = variable(&k);
        let e = with_env("", &[(var.as_str(), value)]).expect_err(&var);
        assert_eq!(e.from, Place::Variable(var.clone()), "{e}");
        assert!(e.to_string().starts_with(&var), "{e}");
    }
}

#[test]
fn what_is_no_setting_stops_the_start_named() {
    let refused = |text: &str, says: &str| {
        let e = read(text).expect_err(text);
        assert!(e.to_string().contains(says), "{text}: {e}");
    };
    refused(
        "[feed]\nurll = https://solana.dad",
        "[feed] has no key urll",
    );
    refused("[feeds]\nurl = https://solana.dad", "[feeds] is no section");
    refused(
        "url = https://solana.dad",
        "url is set before any [section]",
    );
    refused(
        "[feed]\nurl https://solana.dad",
        "neither a [section] nor key = value",
    );
    refused("[route]\nwork = 10\nwork = 20", "route.work: is set twice");
    let e = with_env("", &[("DAD_ROUTER_FEED_URLL", "https://solana.dad")]).expect_err("urll");
    assert!(e.to_string().contains("names no setting"), "{e}");
    // Variables of other programs, and the one naming the file, are not
    // settings.
    let s = with_env(
        "",
        &[("DAD_CONFORMANCE_RPC", "x"), (SETTINGS_FILE, "/nowhere")],
    );
    assert_eq!(s.expect("not settings"), Settings::default());
}

/// The memory variable: unread, 0 or under 1 GiB stops the start, named;
/// unset is no limit; it wins over the file.
#[test]
fn the_memory_variable_under_one_stops_the_start() {
    // Empty is refused too, as the variable alone refuses it: more likely
    // a template left unfilled than no limit.
    for value in ["0.5", "0.999", "0", "0.0", "-1", "8 GB", "eight", ""] {
        let e = with_env("", &[("DAD_ROUTER_MEMORY_MAX_GB", value)]);
        let e = e.expect_err(value);
        assert_eq!(e.from, Place::Variable("DAD_ROUTER_MEMORY_MAX_GB".into()));
        assert_eq!(e.value.as_deref(), Some(value));
        let e = read(&format!("[memory]\nmax_gb = {value}")).expect_err(value);
        assert_eq!(e.key.as_deref(), Some("memory.max_gb"));
    }
    let under = with_env("", &[("DAD_ROUTER_MEMORY_MAX_GB", "0.5")]).expect_err("0.5");
    assert!(under.to_string().contains("is under 1 GiB"), "{under}");
    assert_eq!(read("").expect("unset").memory.max_gb, None);
    assert_eq!(
        read("[memory]\nmax_gb = none").expect("none").memory.max_gb,
        None
    );
    let empty = with_env("", &[("DAD_ROUTER_MEMORY_MAX_GB", "")]).expect_err("empty");
    assert!(empty.to_string().contains("is empty"), "{empty}");
    let one = with_env("", &[("DAD_ROUTER_MEMORY_MAX_GB", "1")]).expect("1");
    assert_eq!(one.memory.max_gb.map(|l| l.bytes()), Some(GIB));
    let over = with_env("[memory]\nmax_gb = 4", &[("DAD_ROUTER_MEMORY_MAX_GB", "8")]);
    assert_eq!(
        over.expect("8").memory.max_gb.map(|l| l.bytes()),
        Some(8 * GIB)
    );
    let half = read("[memory]\nmax_gb = 4.5").expect("4.5");
    assert_eq!(half.memory.max_gb.map(|l| l.bytes()), Some(9 * GIB / 2));
}

/// Of an address, a user and password and what follows the host are
/// never shown: not in what the start prints, not in `Debug`, not in an
/// error, from the file or from a variable, whether the address reads or
/// not.
#[test]
fn an_address_is_shown_masked_wherever_it_is_shown() {
    // An address with a user and a password, written here a piece at a
    // time.
    let with_user =
        |user: &str, password: &str, rest: &str| format!("https://{user}{}{password}@{rest}", ':');
    let text = format!(
        "[rpc]\nurl = {}\n[feed]\nurl = {}\nstandby_url = https://feed.example:443/KEYINPATH40?x=1\n",
        with_user("user", "PASSWORD123", "rpc.example"),
        with_user("u", "FEEDPASS9", "feed.example/"),
    );
    let s = read(&text).expect("reads");
    let printed = s.lines().join("\n") + &format!("{s:?}");
    for secret in [
        "PASSWORD123",
        "FEEDPASS9",
        "user:",
        "u:",
        "KEYINPATH40",
        "x=1",
    ] {
        assert!(!printed.contains(secret), "{secret} shown: {printed}");
    }
    assert!(
        printed.contains("rpc.url = https://***@rpc.example\n"),
        "{printed}"
    );
    assert!(
        printed.contains("feed.url = https://***@feed.example\n"),
        "{printed}"
    );
    assert!(printed.contains("feed.standby_url = https://feed.example:443/***\n"));
    for (var, value, secret) in [
        (
            "DAD_ROUTER_RPC_URL",
            "htps://rpc.example/KEYINPATH42",
            "KEYINPATH42",
        ),
        (
            "DAD_ROUTER_FEED_URL",
            "grpc://feed.example:10000/KEYINPATH43",
            "KEYINPATH43",
        ),
        (
            "DAD_ROUTER_FEED_STANDBY_URL",
            "wss://feed.example/?api-key=KEYINQUERY44",
            "KEYINQUERY44",
        ),
    ] {
        let e = with_env("", &[(var, value)]).expect_err(value);
        assert!(
            !e.to_string().contains(secret) && !format!("{e:?}").contains(secret),
            "{e}"
        );
    }
    let e =
        with_env("", &[("DAD_ROUTER_RPC_URL", "https://rpc.example KEY79")]).expect_err("a space");
    assert!(!e.to_string().contains("KEY79"), "{e}");
    assert_eq!(e.value.as_deref(), Some("https://rpc.example/***"));
    let bad = with_user("user", "PASS46", "rpc example");
    let e = with_env("", &[("DAD_ROUTER_RPC_URL", bad.as_str())]).expect_err("a space");
    assert!(
        !e.to_string().contains("PASS46") && !format!("{e:?}").contains("PASS46"),
        "{e}"
    );
    let e = read("[rpc]\nurl = rpc.example/?api-key=KEYINFILE45\n").expect_err("no scheme");
    assert!(!e.to_string().contains("KEYINFILE45"), "{e}");
    assert_eq!(e.value.as_deref(), Some("rpc.example/***"));
}

/// A token or a secret that does not read is never shown in its error,
/// key by key, in the file and in its variable.
#[test]
fn a_secret_that_does_not_read_is_not_shown_in_its_error() {
    for (section, key, value) in [
        ("feed", "token", "a hidden47"),
        ("feed", "standby_token", "a hidden48"),
        ("rpc", "token", "a hidden49"),
        ("ticket", "secret", "hidden50"),
    ] {
        let k = KEYS
            .iter()
            .find(|k| k.section == section && k.key == key)
            .expect("a key");
        let var = variable(k);
        let from_file = read(&format!("[{section}]\n{key} = {value}")).expect_err(value);
        let from_var = with_env("", &[(var.as_str(), value)]).expect_err(value);
        for e in [from_file, from_var] {
            assert_eq!(e.value.as_deref(), Some("***"), "{e}");
            assert!(!e.to_string().contains("hidden"), "{e}");
        }
    }
}

/// A variable whose value is not text stops the start, named, and its
/// value, a token's maybe, is not shown.
#[cfg(unix)]
#[test]
fn a_value_that_is_not_text_stops_the_start_and_is_not_shown() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let value = OsString::from_vec(b"SECRET51\xff".to_vec());
    let env = [(OsString::from("DAD_ROUTER_RPC_TOKEN"), value)];
    let e = Settings::read_os("", env).expect_err("not text");
    assert_eq!(e.from, Place::Variable("DAD_ROUTER_RPC_TOKEN".into()));
    assert_eq!(e.value, None);
    assert!(!e.to_string().contains("SECRET51"), "{e}");
    let other = [(OsString::from("HOME"), OsString::from_vec(b"\xff".to_vec()))];
    assert_eq!(
        Settings::read_os("", other).expect("not ours"),
        Settings::default()
    );
}

/// What the start prints shows no secret, nor the path of an address,
/// where a provider may hold a key.
#[test]
fn a_secret_is_never_shown() {
    let text = "[feed]\nurl = https://feed.example/abcdef0123\ntoken = feedtoken0123\n\
                [rpc]\nurl = https://rpc.example/?api-key=rpckey0123\ntoken = rpctoken0123\n\
                [ticket]\nsecret = ticketsecret0123456789abcdef0123456789\n";
    let s = read(text).expect("settings");
    let printed = s.lines().join("\n") + &format!("{s:?}");
    for secret in [
        "abcdef0123",
        "feedtoken0123",
        "rpckey0123",
        "rpctoken0123",
        "ticketsecret",
    ] {
        assert!(!printed.contains(secret), "{secret} shown");
    }
    assert!(printed.contains("feed.url = https://feed.example/***"));
    assert!(printed.contains("rpc.url = https://rpc.example/***"));
    assert!(printed.contains("feed.token = ***"));
    assert_eq!(
        s.feed.token.as_ref().map(|t| t.expose()),
        Some("feedtoken0123")
    );
    let e = with_env("", &[("DAD_ROUTER_FEED_TOKEN", "a key")]).expect_err("space");
    assert!(!e.to_string().contains("a key"), "{e}");
    assert_eq!(s.lines().len(), KEYS.len());
}

fn docs(file: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs")
        .join(file);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The page lists every key once, with its variable and its default, and
/// no key the router does not read.
#[test]
fn the_page_of_the_settings_lists_every_key_with_its_variable_and_default() {
    let page = docs("settings.md");
    let rows: Vec<&str> = page.lines().filter(|l| l.starts_with("| `")).collect();
    for k in KEYS {
        let name = format!("| `{}.{}` |", k.section, k.key);
        let row = rows
            .iter()
            .find(|r| r.starts_with(&name))
            .unwrap_or_else(|| panic!("docs/settings.md has no row {name}"));
        assert!(row.contains(&format!("`{}`", variable(&k))), "{row}");
        assert!(row.contains(&format!("`{}`", k.default)), "{row}");
    }
    assert_eq!(
        rows.len(),
        KEYS.len(),
        "docs/settings.md has rows of keys that are not"
    );
    assert!(page.contains("MemoryHigh"));
}

/// The example file reads, and sets what it says it sets.
#[test]
fn the_example_file_reads() {
    let s = read(&docs("router.example.conf")).expect("the example file reads");
    assert_eq!(s.memory.max_gb.map(|l| l.bytes()), Some(8 * GIB));
    assert!(s.state.dir.is_some());
    assert_eq!(s.feed.url.as_str(), "https://grpc.solana.dad");
    // The full profile it runs is not pointed at the public endpoint's
    // one call a second.
    assert_eq!(s.rpc.url.as_str(), "https://rpc.solana.dad");
    assert!(s.rpc.calls_per_second > 1);
}

/// **The guard's settings are the limits of a request that names none**,
/// and say the built-in ones by default.
#[test]
fn the_guards_settings_are_a_requests_limits() {
    use dad_search::guard::Limits;
    assert_eq!(read("").expect("it reads").guard.limits(), Limits::DEFAULT);
    let set =
        read("[guard]\nfee_bps = 200\nimpact_bps = 500\nunknown_impact = serve").expect("it reads");
    assert_eq!(
        set.guard.limits(),
        Limits {
            fee_bps: 200,
            impact_bps: 500,
            unknown_impact: true,
        }
    );
}

/// **`feed.transactions` states what an endpoint did not say**: unset,
/// nothing is stated and the provider's word stands; a switch states it
/// either way, in the file or in the environment.
#[test]
fn the_feeds_transactions_are_stated_by_a_switch_or_not_at_all() {
    let stated = |s: Result<Settings, SettingsError>| s.expect("it reads").feed.transactions;
    assert_eq!(stated(read("")), None);
    assert_eq!(stated(read("[feed]\ntransactions = none")), None);
    assert_eq!(stated(read("[feed]\ntransactions = on")), Some(true));
    assert_eq!(stated(read("[feed]\ntransactions = false")), Some(false));
    let env = [("DAD_ROUTER_FEED_TRANSACTIONS", "true")];
    assert_eq!(stated(with_env("", &env)), Some(true));
    let said = read("[feed]\ntransactions = some").unwrap_err().to_string();
    assert!(said.contains("feed.transactions"), "{said}");
}

/// **`feed.zstd` is off unless set**, by a switch and nothing else.
#[test]
fn the_feeds_are_asked_to_compress_only_where_a_switch_says_so() {
    let set = |s: Result<Settings, SettingsError>| s.expect("it reads").feed.zstd;
    assert!(!set(read("")));
    assert!(set(read("[feed]\nzstd = on")));
    assert!(!set(with_env(
        "[feed]\nzstd = on",
        &[("DAD_ROUTER_FEED_ZSTD", "off")]
    )));
    let said = read("[feed]\nzstd = gzip").unwrap_err().to_string();
    assert!(said.contains("feed.zstd"), "{said}");
}

/// **`route.helpers` is none unless set**: `auto` is the cores' table, a
/// number is so many, and more than the crew has stops the start.
#[test]
fn the_crew_is_off_unless_set() {
    let helpers = |s: Result<Settings, SettingsError>| s.expect("it reads").route.helpers;
    assert_eq!(helpers(read("")), Some(0));
    assert_eq!(helpers(read("[route]\nhelpers = auto")), None);
    assert_eq!(helpers(read("[route]\nhelpers = 3")), Some(3));
    let env = [("DAD_ROUTER_ROUTE_HELPERS", "2")];
    assert_eq!(helpers(with_env("", &env)), Some(2));
    let said = read("[route]\nhelpers = 5").unwrap_err().to_string();
    assert!(said.contains("route.helpers"), "{said}");
}

/// **`listen.max_connections`**: 4096 unset, read from the file and the
/// environment, never 0.
#[test]
fn the_connections_a_port_holds_are_a_setting() {
    assert_eq!(read("").expect("defaults").listen.max_connections, 4_096);
    let s = read("[listen]\nmax_connections = 64\n").expect("the file");
    assert_eq!(s.listen.max_connections, 64);
    let s = with_env("", &[("DAD_ROUTER_LISTEN_MAX_CONNECTIONS", "8")]).expect("the env");
    assert_eq!(s.listen.max_connections, 8);
    assert!(read("[listen]\nmax_connections = 0\n").is_err());
}
