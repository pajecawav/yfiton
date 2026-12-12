use serde::{Deserialize, Serialize};

use crate::params::{NotifyParams, Urgency};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationRule {
    pub app: String,
    pub delivery: DeliveryRule,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeliveryRule {
    HistoryOnly,
    PopupOnly,
    Ignore,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Delivery {
    pub popup: bool,
    pub history: bool,
}

pub fn decide(
    notification: &NotifyParams,
    rule: Option<DeliveryRule>,
    app_muted: bool,
    popups_blocked: bool,
) -> Delivery {
    match rule {
        Some(DeliveryRule::Ignore) => Delivery {
            popup: false,
            history: false,
        },
        Some(DeliveryRule::HistoryOnly) => Delivery {
            popup: false,
            history: true,
        },
        _ if app_muted && notification.urgency != Urgency::Critical => Delivery {
            popup: false,
            history: true,
        },
        _ => Delivery {
            popup: !popups_blocked,
            history: !notification.ignore_cc() && !matches!(rule, Some(DeliveryRule::PopupOnly)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification() -> NotifyParams {
        NotifyParams::parse(
            1,
            "Chat",
            0,
            "",
            "Message",
            "",
            &[],
            &Default::default(),
            -1,
        )
    }

    #[test]
    fn temporary_mute_keeps_noncritical_notifications_in_history() {
        let mut note = notification();
        note.transient = true;
        note.swaync_bypass_dnd = true;
        let delivery = decide(&note, Some(DeliveryRule::PopupOnly), true, false);
        assert_eq!(
            delivery,
            Delivery {
                popup: false,
                history: true
            }
        );

        note.urgency = Urgency::Critical;
        let delivery = decide(&note, None, true, false);
        assert_eq!(
            delivery,
            Delivery {
                popup: true,
                history: false
            }
        );
    }

    #[test]
    fn explicit_ignore_and_history_rules_apply_even_to_critical() {
        let mut note = notification();
        note.urgency = Urgency::Critical;
        assert_eq!(
            decide(&note, Some(DeliveryRule::Ignore), true, false),
            Delivery {
                popup: false,
                history: false
            },
        );
        assert_eq!(
            decide(&note, Some(DeliveryRule::HistoryOnly), false, false),
            Delivery {
                popup: false,
                history: true
            },
        );
    }

    #[test]
    fn popup_only_never_spills_into_history_when_popups_are_blocked() {
        assert_eq!(
            decide(&notification(), Some(DeliveryRule::PopupOnly), false, true),
            Delivery {
                popup: false,
                history: false
            },
        );
    }
}
