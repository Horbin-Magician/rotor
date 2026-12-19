//! Independent audio inputs for a screen recording. Both require explicit opt-in.
use crate::{settings::keys, Config};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioSource {
    System,
    Microphone,
}

impl AudioSource {
    pub const ALL: [Self; 2] = [Self::System, Self::Microphone];

    pub fn key(self) -> &'static str {
        match self {
            Self::System => keys::RECORD_SYSTEM_AUDIO,
            Self::Microphone => keys::RECORD_MICROPHONE,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioPair<T> {
    pub system: T,
    pub microphone: T,
}

impl<T> std::ops::Index<AudioSource> for AudioPair<T> {
    type Output = T;
    fn index(&self, source: AudioSource) -> &T {
        match source {
            AudioSource::System => &self.system,
            AudioSource::Microphone => &self.microphone,
        }
    }
}

impl<T> std::ops::IndexMut<AudioSource> for AudioPair<T> {
    fn index_mut(&mut self, source: AudioSource) -> &mut T {
        match source {
            AudioSource::System => &mut self.system,
            AudioSource::Microphone => &mut self.microphone,
        }
    }
}

pub type AudioSources = AudioPair<bool>;

impl AudioSources {
    pub fn from_config(config: &Config) -> Self {
        let mut sources = Self::default();
        for source in AudioSource::ALL {
            sources[source] = config.get(source.key()).is_some_and(|s| s == "true");
        }
        sources
    }

    pub fn any(self) -> bool {
        self.system || self.microphone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_audio_only_enables_explicit_choices() {
        let mut config = Config::new();
        assert!(!AudioSources::from_config(&config).any());
        config.insert(keys::RECORD_SYSTEM_AUDIO.into(), "true".into());
        config.insert(keys::RECORD_MICROPHONE.into(), "invalid".into());
        let sources = AudioSources::from_config(&config);
        assert!(sources.system);
        assert!(!sources.microphone);
    }
}
