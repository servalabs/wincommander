// flow_camera.rs — camera-triggered Flows.
//
// Privacy Shield publishes its camera detections on the `privacy-shield-event`
// bus as gaze kinds, and the Flow engine matches them with `GazeTrigger`. A
// rule written with the older `CameraTrigger { event }` shape names one of
// those same detections, so it is accepted by rewriting it to the equivalent
// `GazeTrigger` when the rule is saved. An event name that is not a Privacy
// Shield detection is rejected rather than saved as a rule that can never fire.

use serde_json::{json, Value};

const GAZE_KINDS: [&str; 4] = ["look_away", "no_face", "multiple_faces", "secondary_device"];

fn gaze_kind_for(event: &str) -> Option<String> {
    let kind = crate::flow_bridge::normalize_gaze_kind(event);
    GAZE_KINDS.contains(&kind.as_str()).then_some(kind)
}

/// Rewrite every `CameraTrigger` in `rule` to the matching `GazeTrigger`.
pub fn lower_camera_triggers(rule: &mut Value) -> Result<(), String> {
    let Some(triggers) = rule.get_mut("triggers").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for trigger in triggers {
        if trigger.get("type").and_then(Value::as_str) != Some("CameraTrigger") {
            continue;
        }
        let event = trigger.get("event").and_then(Value::as_str).unwrap_or("");
        let kind = gaze_kind_for(event).ok_or_else(|| {
            format!(
                "'{event}' is not a Privacy Shield event. Use one of: {}.",
                GAZE_KINDS.join(", ")
            )
        })?;
        *trigger = json!({ "type": "GazeTrigger", "kind": kind });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_trigger(trigger: Value) -> Value {
        json!({ "id": "r", "triggers": [trigger, { "type": "USBTrigger", "mode": "insert" }] })
    }

    #[test]
    fn camera_triggers_become_the_matching_gaze_trigger() {
        for (event, kind) in [
            ("look_away", "look_away"),
            ("lookAway", "look_away"),
            ("no-face", "no_face"),
            ("multiple_faces", "multiple_faces"),
            ("phone", "secondary_device"),
        ] {
            let mut rule = with_trigger(json!({ "type": "CameraTrigger", "event": event }));
            lower_camera_triggers(&mut rule).unwrap();
            assert_eq!(
                rule["triggers"][0],
                json!({ "type": "GazeTrigger", "kind": kind }),
                "{event}"
            );
            assert_eq!(
                rule["triggers"][1]["type"], "USBTrigger",
                "other triggers are untouched"
            );
        }
    }

    #[test]
    fn an_event_that_privacy_shield_never_emits_is_rejected() {
        for event in ["", "face_detected", "motion"] {
            let mut rule = with_trigger(json!({ "type": "CameraTrigger", "event": event }));
            let error = lower_camera_triggers(&mut rule).unwrap_err();
            assert!(
                error.contains("not a Privacy Shield event"),
                "{event}: {error}"
            );
        }
    }

    #[test]
    fn rules_without_camera_triggers_are_unchanged() {
        let mut rule = with_trigger(json!({ "type": "GazeTrigger", "kind": "no_face" }));
        let before = rule.clone();
        lower_camera_triggers(&mut rule).unwrap();
        assert_eq!(rule, before);
        let mut bare = json!({ "id": "r" });
        assert!(lower_camera_triggers(&mut bare).is_ok());
    }
}
