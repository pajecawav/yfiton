// yfiton-client — control CLI for the yfiton notification daemon
// License: GPL-3.0-only
use std::io::{self, Write};

use clap::{Parser, Subcommand};
use zbus::blocking::{Connection, MessageIterator, Proxy, fdo::DBusProxy};
use zbus::proxy::MethodFlags;

const CC: &str = "io.github.pajecawav.yfiton.cc";
const PATH: &str = "/io/github/pajecawav/yfiton/cc";

#[derive(Parser)]
#[command(
    name = "yfiton-client",
    version,
    about = "Control the yfiton notification daemon"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Toggle the control center's visibility
    ToggleCc,
    /// Show the control center
    ShowCc,
    /// Hide the control center
    HideCc,
    /// Toggle Do Not Disturb; prints the new state
    ToggleDnd,
    /// Enable Do Not Disturb
    DndOn,
    /// Disable Do Not Disturb
    DndOff,
    /// Print the Do Not Disturb state (true/false)
    IsDnd,
    /// Print the number of live notifications
    Count,
    /// Stream notification status as Waybar JSON
    Waybar,
    /// Close all notifications
    CloseAll,
    /// Close the most recent notification
    CloseLatest,
    /// Reload the daemon config and CSS
    Reload,
    /// Print the active inhibitors, one per line
    Inhibitors,
    /// Add a named inhibitor
    AddInhibitor { name: String },
    /// Remove a named inhibitor
    RemoveInhibitor { name: String },
    /// Print shell completions to stdout
    Completions { shell: clap_complete::Shell },
}

fn main() {
    let cli = Cli::parse();
    std::process::exit(run(cli.command));
}

fn call(conn: &Connection, method: &str) -> zbus::Result<()> {
    conn.call_method(Some(CC), PATH, Some(CC), method, &())?;
    Ok(())
}

fn call_bool(conn: &Connection, method: &str, v: bool) -> zbus::Result<()> {
    conn.call_method(Some(CC), PATH, Some(CC), method, &(v,))?;
    Ok(())
}

fn call_str(conn: &Connection, method: &str, v: &str) -> zbus::Result<()> {
    conn.call_method(Some(CC), PATH, Some(CC), method, &(v,))?;
    Ok(())
}

fn run(cmd: Command) -> i32 {
    let Ok(conn) = Connection::session() else {
        eprintln!("yfiton-client: session bus unavailable");
        return 1;
    };

    let result: Result<(), Box<dyn std::error::Error>> = (|| {
        match cmd {
            Command::Completions { shell } => {
                use clap::CommandFactory;
                let mut cmd = Cli::command();
                clap_complete::generate(shell, &mut cmd, "yfiton-client", &mut std::io::stdout());
                return Ok(());
            }
            Command::ToggleCc => call(&conn, "ToggleControlCenter")?,
            Command::ShowCc => call_bool(&conn, "ControlCenterVisibility", true)?,
            Command::HideCc => call_bool(&conn, "ControlCenterVisibility", false)?,
            Command::ToggleDnd => {
                let reply = conn.call_method(Some(CC), PATH, Some(CC), "ToggleDnd", &())?;
                let state: bool = reply.body().deserialize()?;
                println!("{state}");
            }
            Command::DndOn => call_bool(&conn, "SetDnd", true)?,
            Command::DndOff => call_bool(&conn, "SetDnd", false)?,
            Command::IsDnd => {
                let reply = conn.call_method(Some(CC), PATH, Some(CC), "IsDnd", &())?;
                let state: bool = reply.body().deserialize()?;
                println!("{state}");
            }
            Command::Count => {
                let reply =
                    conn.call_method(Some(CC), PATH, Some(CC), "NumberNotifications", &())?;
                let n: u32 = reply.body().deserialize()?;
                println!("{n}");
            }
            Command::Waybar => watch_waybar(&conn)?,
            Command::CloseAll => call(&conn, "CloseAll")?,
            Command::CloseLatest => call(&conn, "CloseLatest")?,
            Command::Reload => call(&conn, "ReloadConfig")?,
            Command::Inhibitors => {
                let reply = conn.call_method(Some(CC), PATH, Some(CC), "GetInhibitors", &())?;
                let list: Vec<String> = reply.body().deserialize()?;
                for name in list {
                    println!("{name}");
                }
            }
            Command::AddInhibitor { name } => call_str(&conn, "AddInhibitor", &name)?,
            Command::RemoveInhibitor { name } => call_str(&conn, "RemoveInhibitor", &name)?,
        }
        Ok(())
    })();

    if let Err(e) = result {
        eprintln!("yfiton-client: {e} (is yfiton running?)");
        return 1;
    }
    0
}

fn watch_waybar(conn: &Connection) -> Result<(), Box<dyn std::error::Error>> {
    let signals = Connection::session()?;
    let bus = DBusProxy::new(&signals)?;
    let messages = MessageIterator::from(&signals);
    // Install both rules before reading the initial state, so changes
    // during startup or a daemon restart also wake the reader.
    for rule in [
        format!(
            "type='signal',sender='{CC}',interface='{CC}',path='{PATH}',member='StatusChanged'"
        ),
        format!(
            "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
             member='NameOwnerChanged',arg0='{CC}'"
        ),
    ] {
        bus.add_match_rule(rule.as_str().try_into()?)?;
    }
    let proxy = Proxy::new(conn, CC, PATH, CC)?;
    let mut previous = None;
    let mut out = io::stdout().lock();
    for event in std::iter::once(None).chain(messages.map(Some)) {
        if let Some(message) = event
            && message?.message_type() != zbus::message::Type::Signal
        {
            continue;
        }
        let status: Option<(u32, bool, bool)> =
            match proxy.call_with_flags("GetStatus", MethodFlags::NoAutoStart.into(), &()) {
                Ok(status) => status,
                Err(zbus::Error::MethodError(name, _, _))
                    if matches!(
                        name.as_str(),
                        "org.freedesktop.DBus.Error.ServiceUnknown"
                            | "org.freedesktop.DBus.Error.NameHasNoOwner"
                    ) =>
                {
                    None
                }
                Err(error) => return Err(error.into()),
            };
        if previous == Some(status) {
            continue;
        }
        previous = Some(status);
        let line = waybar_line(status);
        if let Err(error) = writeln!(out, "{line}").and_then(|_| out.flush()) {
            if error.kind() == io::ErrorKind::BrokenPipe {
                break;
            }
            return Err(error.into());
        }
    }
    Ok(())
}

fn waybar_line(status: Option<(u32, bool, bool)>) -> serde_json::Value {
    let Some((unread, dnd, open)) = status else {
        return serde_json::json!({
            "text": "", "alt": "offline", "tooltip": "Yfiton is not running", "class": "offline",
        });
    };
    let mut classes = Vec::new();
    if unread != 0 {
        classes.push("unread");
    }
    if dnd {
        classes.push("dnd");
    }
    if open {
        classes.push("open");
    }
    let text = if unread == 0 {
        String::new()
    } else {
        format!(" {unread}")
    };
    let dnd_label = if dnd { "on" } else { "off" };
    serde_json::json!({
        "text": text,
        "alt": if dnd { "dnd" } else { "bell" },
        "tooltip": format!("Unread notifications: {unread}\nDo Not Disturb: {dnd_label}"),
        "class": classes,
    })
}
