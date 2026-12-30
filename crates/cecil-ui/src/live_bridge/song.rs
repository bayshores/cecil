//! What the window hears of sounds and songs: their waves, their sections, and how far one is made
//! ready to be cut up.

use super::*;

/// Whether `event` is about a song that is being made ready; the window hears where it stands.
pub(super) fn tell_work(
    event: &Value,
    queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &broadcast::Sender<()>,
) -> bool {
    if event["type"] != cecil_agent::song_work::EVENT {
        return false;
    }
    let project_id = event_words(event, "projectId");
    if let Some(now) = cecil_agent::song_work::now(&project_id) {
        push_event(queue, notify, LiveEvent::SongWork { project_id, now });
    }
    true
}

/// A quiet voice is heard well beside loud drums, so in the rows of the parts it is drawn higher
/// than its bare numbers. Next to nothing stays next to nothing.
fn as_heard(mut peaks: cecil_audio::AudioPeaksSidecar) -> cecil_audio::AudioPeaksSidecar {
    peaks.peaks.iter_mut().for_each(|peak| *peak = peak.sqrt());
    peaks
}

impl LiveDesktopBridge {
    /// The waveform peaks of the library file a timeline sound clip plays: the kept ones, else
    /// made once on a blocking thread (one decode at a time, low priority). The answer is
    /// `LiveEvent::SoundPeaks`.
    pub fn request_sound_peaks(&self, src: String) {
        let service = Arc::clone(&self.service);
        let queue = Arc::clone(&self.event_rx);
        let notify = self.notify_tx.clone();
        self.rt.spawn(async move {
            let (peaks, beats) =
                cecil_agent::audio_peaks::sound_peaks_and_beats(&service, &src).await;
            let peaks = peaks.map(Arc::new);
            push_event(&queue, &notify, LiveEvent::SoundPeaks { src, peaks, beats });
        });
    }

    /// The sections of a song, as `LiveEvent::SongSections`: none while it is not measured.
    pub fn request_song_sections(&self, src: String) {
        let service = Arc::clone(&self.service);
        let queue = Arc::clone(&self.event_rx);
        let notify = self.notify_tx.clone();
        self.rt.spawn(async move {
            let sections = cecil_agent::audio_peaks::song_sections(&service, &src).await;
            push_event(&queue, &notify, LiveEvent::SongSections { src, sections });
        });
    }

    /// The peaks of each part of a song, one `LiveEvent::SoundPeaks` a part.
    pub fn request_song_parts(&self, src: String) {
        let service = Arc::clone(&self.service);
        let queue = Arc::clone(&self.event_rx);
        let notify = self.notify_tx.clone();
        self.rt.spawn(async move {
            let parts = cecil_agent::audio_peaks::song_part_peaks(&service, &src).await;
            for (index, part) in cecil_schema::SongPart::ALL.into_iter().enumerate() {
                let peaks = (parts.as_ref())
                    .map(|parts| parts[index].clone())
                    .filter(|peaks| peaks.available)
                    .map(|peaks| Arc::new(as_heard(peaks)));
                let src = crate::timeline::song_rows::part_source(&src, part);
                let beats = Vec::new();
                push_event(&queue, &notify, LiveEvent::SoundPeaks { src, peaks, beats });
            }
        });
    }
}
