//! Notification scripting, ported from swaync's configModel Script:
//! run `exec` through `sh -c` with SWAYNC_* environment variables when a
//! notification matches all configured matchers.

use crate::config::{Script, ScriptRunOn};
use crate::params::NotifyParams;

pub fn run_scripts(scripts: &[Script], param: &NotifyParams, run_on: ScriptRunOn) {
    for script in scripts {
        if script.run_on != run_on || !matches(script, param) {
            continue;
        }
        let cmd = script.exec.clone();
        let env = env_for(param);
        std::thread::spawn(move || {
            let _ = std::process::Command::new("sh")
                .arg("-c")
                .arg(&cmd)
                .envs(env)
                .status();
        });
        // swaync runs only the first matching script.
        break;
    }
}

fn matches(script: &Script, param: &NotifyParams) -> bool {
    let eq = |opt: &Option<String>, actual: &str| {
        opt.as_ref().is_none_or(|m| !m.is_empty() && m == actual)
    };
    eq(&script.app_name, &param.app_name)
        && eq(&script.summary, &param.summary)
        && eq(&script.body, &param.body)
        && eq(&script.category, &param.category)
        && eq(
            &script.desktop_entry,
            param.desktop_entry.as_deref().unwrap_or(""),
        )
        && script.urgency.is_none_or(|u| {
            Some(u)
                == match param.urgency {
                    crate::params::Urgency::Low => Some(0),
                    crate::params::Urgency::Normal => Some(1),
                    crate::params::Urgency::Critical => Some(2),
                }
        })
}

/// SWAYNC_* environment variables (swaync-compatible).
fn env_for(param: &NotifyParams) -> Vec<(String, String)> {
    let urgency = match param.urgency {
        crate::params::Urgency::Low => "Low",
        crate::params::Urgency::Normal => "Normal",
        crate::params::Urgency::Critical => "Critical",
    };
    let mut env = vec![
        ("SWAYNC_APP_NAME".to_string(), param.app_name.clone()),
        ("SWAYNC_SUMMARY".to_string(), param.summary.clone()),
        ("SWAYNC_BODY".to_string(), param.body.clone()),
        ("SWAYNC_URGENCY".to_string(), urgency.to_string()),
        ("SWAYNC_CATEGORY".to_string(), param.category.clone()),
        ("SWAYNC_SOUND_NAME".to_string(), param.sound_name.clone()),
        ("SWAYNC_SOUND_FILE".to_string(), param.sound_file.clone()),
        ("SWAYNC_ID".to_string(), param.applied_id.to_string()),
        (
            "SWAYNC_REPLACES_ID".to_string(),
            param.replaces_id.to_string(),
        ),
        ("SWAYNC_TIME".to_string(), param.time.to_string()),
        (
            "SWAYNC_DESKTOP_ENTRY".to_string(),
            param.desktop_entry.clone().unwrap_or_default(),
        ),
    ];
    for (k, v) in param.hints_for_scripts() {
        env.push((
            format!("SWAYNC_HINT_{}", k.replace('-', "_").to_uppercase()),
            v.clone(),
        ));
    }
    env
}
