use serde_json::Value;

/// Which releases the app updates itself to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    /// Stored under two other names by Quadrant-Native, which became Quadrant.
    #[serde(alias = "gpui-preview", alias = "gpui-experimental")]
    Preview,
}

impl Channel {
    /// In the order the app lists them.
    pub const ALL: [Self; 2] = [Self::Stable, Self::Preview];

    /// The stored value, which is also the channel's name on the update server
    /// and its locale key.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
        }
    }
}

impl std::fmt::Display for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<Channel> for Value {
    fn from(channel: Channel) -> Self {
        channel.as_str().into()
    }
}
