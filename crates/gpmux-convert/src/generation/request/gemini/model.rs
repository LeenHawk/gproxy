//! What the target model accepts, from its public name.

/// How a model is told how much to think.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Budget,
    Level,
    Both,
}

pub(super) struct Model {
    /// Checks for its own signature on earlier calls.
    pub signed_calls: bool,
    pub control: Control,
    pub minimal: bool,
    /// Temperature, top-p and top-k.
    pub sampling: bool,
    pub candidates: bool,
}

impl Model {
    pub fn new(name: Option<&str>) -> Self {
        let name = name
            .and_then(|name| name.rsplit('/').next())
            .unwrap_or_default();
        let major: Option<u32> = name.strip_prefix("gemini-").and_then(|rest| {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            rest[..digits].parse().ok()
        });
        let helium = name == "gemini-helium";
        let latest = matches!(name, "gemini-flash-latest" | "gemini-pro-latest");
        let flash_38 = name == "gemini-3.8-flash";
        let level = flash_38
            || matches!(
                name,
                "gemini-4-argon"
                    | "gemini-4-neon"
                    | "gemini-4-neon-low"
                    | "gemini-4-neon-medium"
                    | "gemini-4-neon-high"
                    | "gemini-4-neon-xhigh"
            );
        let low_floor = matches!(name, "gemini-4-carbon" | "gemini-4-hydrogen");
        Self {
            signed_calls: helium || latest || major.is_some_and(|major| major >= 3),
            control: if level {
                Control::Level
            } else if major.is_some_and(|major| major < 3) {
                Control::Budget
            } else {
                Control::Both
            },
            minimal: !level && !low_floor,
            sampling: !(level || low_floor || helium || name == "gemini-3.6-flash"),
            candidates: !(flash_38 || low_floor || helium),
        }
    }
}
