// yfiton-client — control CLI for the yfiton notification daemon
// License: GPL-3.0-only
use clap::{Parser, Subcommand};
use zbus::blocking::Connection;
use zbus::zvariant::Value;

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

    let result: zbus::Result<()> = (|| {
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
        let _ = Value::from(0u8); // keep import when no bool args compile away
        eprintln!("yfiton-client: {e} (is yfiton running?)");
        return 1;
    }
    0
}
