//! A song's drums, bass, voices and the rest as four sound files, made once a song and kept in
//! `<data>/cache/stems` (512 MB, oldest first). A mix with `stemMix` and `detect_beats {part}`
//! read the same files; lip sync splits only the seconds of its line. A model splits the song on
//! the graphics chip of a Mac; until it is here, and on other computers, a rough way does
//! (cecil_ml::stems), and the agent's answer says so.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::Duration;

use cecil_audio::remix_chords::Clash;
use cecil_audio::remix_faults::Sung;
use cecil_audio::remix_shape::Shape;
use cecil_audio::song_mix::ExternalStemBuffers;
use cecil_audio::{DecodedClipCache, StereoAudio, WavSampleFormat};
use cecil_audio_plan::SongPart;
use cecil_ml::stems::{SONG_RATE, SongParts, Stereo, clean_voice, split_song, split_song_roughly};
use cecil_ml::transcribe::WhisperModelSpec;
use cecil_platform::{HelperDiscovery, HelperKind};
use cecil_schema::{Document, Layer, RemixFault, Scene, SongRemix};
use cecil_store::{CachePruner, MediaLibrary, parse_media_source};
use serde_json::json;

use crate::AgentService;
use crate::audio_measure::MAX_SECONDS;
use crate::core_model::{Halves, Model};
use crate::file_cache::{cache_key, file_stamp};
use crate::local_models::{LocalModel, NotYet, here, ready};
use crate::song_work::Splitting;

/// SCNet in its large form (110 MB, MIT; docs/bundled-tools.md).
pub(crate) const SONG_PARTS: LocalModel = LocalModel {
    key: "song-parts",
    title: "Song parts",
    does: "You can turn the drums, bass, or singing up, down, or off.",
    ask: "Turn the voice off in this song while I talk",
    without: "Drums, bass and voice bleed into each other a bit.",
    needs: None,
    name: "the song splitting model",
    folder: "cecil/song-parts",
    setting: "CECIL_STEMS_DOWNLOAD",
    library: false,
    files: &[
        (
            "splitter.mlpackage",
            WhisperModelSpec {
                file: "Manifest.json",
                url: "https://github.com/bayshores/cecil/releases/download/song-parts-1/splitter-Manifest.json",
                bytes: 617,
                sha256: "019dbd70a7bb4f2fae60a5d5a1c58e7011f8e16110897ad765cacca120f455e6",
            },
        ),
        (
            "splitter.mlpackage/Data/com.apple.CoreML",
            WhisperModelSpec {
                file: "model.mlmodel",
                url: "https://github.com/bayshores/cecil/releases/download/song-parts-1/splitter-model.mlmodel",
                bytes: 627_188,
                sha256: "a002bc37a039b37d484e7620c4bb6b194560225e0c0a82ac66e303cfa19b4a86",
            },
        ),
        ("splitter.mlpackage/Data/com.apple.CoreML/weights", WEIGHTS),
    ],
};
const WEIGHTS: WhisperModelSpec<'static> = WhisperModelSpec {
    file: "weight.bin",
    url: "https://github.com/bayshores/cecil/releases/download/song-parts-1/splitter-weight.bin",
    bytes: 109_265_120,
    sha256: "c4ac76ef8e9257ada29331b0af28ff40d3fd2328c1884376dabf4f3fe967ae88",
};
/// Names the rough way in the key of what it made. Goes up when the way changes.
const ROUGH: &str = "rough 2";
/// How long a call that needs the parts waits for them before it says "ask again".
const WAIT: Duration = Duration::from_secs(50);

/// Seconds of a song, from and to.
type Stretch = (f64, f64);

/// The four files of one song, or of a stretch of it.
pub(crate) struct PartFiles {
    folder: PathBuf,
}

impl PartFiles {
    pub(crate) fn of(&self, part: SongPart) -> PathBuf {
        self.folder.join(format!("{}.wav", part.name()))
    }

    fn here(&self) -> bool {
        SongPart::ALL.iter().all(|part| self.of(*part).is_file())
    }
}

/// The model, and the helper that runs it.
struct Splitter {
    helper: PathBuf,
    package: PathBuf,
}

impl Splitter {
    fn here(data_dir: &Path) -> Option<Self> {
        let package = SONG_PARTS.home(data_dir).join("splitter.mlpackage");
        let helper = here(&SONG_PARTS, data_dir).then(helper).flatten()?;
        Some(Self { helper, package })
    }

    fn split(&self, song: &Stereo, told: &Splitting) -> Result<SongParts, String> {
        let mut model = Model::open(&self.helper, &self.package)?;
        split_song(
            song,
            |piece| Ok(model.read(&Halves::of(piece))?.floats()),
            |step| told.step(step),
        )
    }
}

fn helper() -> Option<PathBuf> {
    HelperDiscovery::for_current_process(None).resolve(HelperKind::Cutout)
}

/// The size in MB of the model that splits songs, while it is on its way.
pub(crate) fn fetches() -> Option<u64> {
    let bytes = || {
        SONG_PARTS
            .files
            .iter()
            .map(|(_, spec)| spec.bytes)
            .sum::<u64>()
    };
    crate::local_models::coming(&SONG_PARTS).then(|| bytes().div_ceil(1_000_000))
}

/// Makes the good way ready.
async fn good_way(svc: &AgentService) -> Result<(), NotYet> {
    ready(&SONG_PARTS, svc.config()).await?;
    let no_helper = "the cecil-cutout helper, which runs the model, is not here (cecil.app has it)";
    helper()
        .map(drop)
        .ok_or_else(|| NotYet::Off(no_helper.into()))
}

/// Where the parts of `song` are kept: another file or another way to split is another folder.
fn files_of(
    data_dir: &Path,
    song: &Path,
    stretch: Option<Stretch>,
    splitter: Option<&Splitter>,
) -> PartFiles {
    let (bytes, modified) = file_stamp(song);
    let way = splitter.map_or(ROUGH, |_| WEIGHTS.sha256);
    let name = song.file_name().unwrap_or_default().to_string_lossy();
    let key = cache_key(&json!([name, bytes, modified.to_string(), way, stretch]));
    PartFiles {
        folder: CachePruner::new(data_dir).stems_dir().join(key),
    }
}

/// The parts of `song` when they are made already.
fn kept(data_dir: &Path, song: &Path) -> Option<PartFiles> {
    let splitter = Splitter::here(data_dir);
    Some(files_of(data_dir, song, None, splitter.as_ref())).filter(PartFiles::here)
}

/// Why a whole song is not split: ten minutes take 1.4 GB of memory and 420 MB of files.
fn too_long(seconds: f64) -> Option<String> {
    let most = MAX_SECONDS / 60;
    (seconds > MAX_SECONDS as f64).then(|| {
        format!("cecil splits songs of up to {most} minutes into their parts, and this file is longer. Import a shorter cut of it, with the part you need.")
    })
}

/// [`too_long`] by what the file tells of its length, without reading its sound.
fn told_too_long(song: &Path) -> Option<String> {
    let told = cecil_audio::probe_audio_file(song).ok()?;
    too_long(told.duration_seconds?)
}

/// The sound to split. A file that does not tell its length is read up to the limit.
fn sound_of(song: &Path, stretch: Option<Stretch>) -> Result<Stereo, String> {
    let stretch = match stretch {
        Some(stretch) => stretch,
        None => match told_too_long(song) {
            Some(why) => return Err(why),
            None => (0.0, MAX_SECONDS as f64 + 1.0),
        },
    };
    let sound = cecil_audio::decode_media_sound_part(song, SONG_RATE, stretch)
        .map_err(|e| e.to_string())?
        .filter(|sound| !sound.left.is_empty())
        .ok_or("the file has no sound")?;
    too_long(sound.duration_seconds()).map_or(Ok([sound.left, sound.right]), Err)
}

/// The parts of `song`, or of a stretch of it, made now when they are not kept: about 30 s for
/// three minutes.
pub(crate) fn split(
    data_dir: &Path,
    song: &Path,
    stretch: Option<Stretch>,
) -> Result<PartFiles, String> {
    /// One song at a time. A second call for the same song finds the first one's files.
    static ONE: Mutex<()> = Mutex::new(());
    let splitter = Splitter::here(data_dir);
    let files = files_of(data_dir, song, stretch, splitter.as_ref());
    if files.here() {
        return Ok(files);
    }
    // A remix is laid again from the parts of its song. When that song is gone, the remix is split
    // like any other.
    let laid = kept_remix(song).and_then(|remix| laid_again(data_dir, song, &remix).ok());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if files.here() {
        return Ok(files);
    }
    if let Some(parts) = laid {
        keep(parts, &files).map_err(|e| format!("the parts could not be saved: {e}"))?;
        return Ok(files);
    }
    let sound = sound_of(song, stretch)?;
    let parts = match &splitter {
        Some(splitter) => splitter.split(&sound, &Splitting::of(song))?,
        None => split_song_roughly(&sound),
    };
    drop(sound);
    let sound = |[left, right]: Stereo| StereoAudio::new(left, right, SONG_RATE, SONG_RATE, 2);
    let parts = [parts.drums, parts.bass, parts.vocals, parts.other].map(sound);
    keep(parts, &files).map_err(|e| format!("the parts could not be saved: {e}"))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let _ = CachePruner::new(data_dir).prune_stems(None, None, now);
    Ok(files)
}

/// Writes the four files beside their place, then puts them there together.
fn keep(parts: [StereoAudio; 4], files: &PartFiles) -> Result<(), cecil_audio::AudioError> {
    let making = files
        .folder
        .with_extension(format!("{}.part", std::process::id()));
    std::fs::create_dir_all(&making)?;
    let made = PartFiles { folder: making };
    for (part, sound) in SongPart::ALL.into_iter().zip(parts) {
        // A piece of a remix may be louder than a file of whole numbers holds.
        let over = (sound.left.iter().chain(&sound.right)).any(|sample| sample.abs() > 1.0);
        let format = if over {
            WavSampleFormat::Float32
        } else {
            WavSampleFormat::Pcm16
        };
        cecil_audio::write_wav_file(&made.of(part), &sound, format)?;
    }
    Ok(cecil_store::atomic::replace_folder(
        &made.folder,
        &files.folder,
    )?)
}

impl PartFiles {
    /// The song a person works on is not the first one the cache lets go. Its waves and its words,
    /// kept beside the parts, stay as new as they are, or they would be made again.
    fn used_now(&self) {
        let now = std::time::SystemTime::now();
        for file in std::fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .flatten()
        {
            if let Ok(file) = std::fs::File::options().append(true).open(file.path()) {
                let _ = file.set_modified(now);
            }
        }
    }
}

/// Beside a remix's file: the pieces it was laid from.
const REMIX: &str = ".remix";

fn kept_remix(file: &Path) -> Option<SongRemix> {
    let text = std::fs::read(crate::audio_measure::sidecar(file, REMIX)).ok()?;
    serde_json::from_slice(&text).ok()
}

fn laid_again(data_dir: &Path, file: &Path, remix: &SongRemix) -> Result<[StereoAudio; 4], String> {
    let song = parse_media_source(&remix.song).ok_or("no song")?;
    let song = file.with_file_name(song.id);
    Ok(remixed(&split(data_dir, &song, None)?, remix, &[])?.made)
}

/// The sound of a remix, and what was measured of it.
pub(crate) struct Remixed {
    pub made: [StereoAudio; 4],
    pub faults: Vec<RemixFault>,
    pub clashes: Vec<Clash>,
    pub sung: Sung,
    pub shape: Shape,
}

/// The four parts of a remix from the parts of its song. `words`: when the song's words are sung.
/// Blocking.
pub(crate) fn remixed(
    parts: &PartFiles,
    remix: &SongRemix,
    words: &[[f64; 2]],
) -> Result<Remixed, String> {
    let read = |part| {
        cecil_audio::decode_file(&parts.of(part), Some(SONG_RATE)).map_err(|e| e.to_string())
    };
    let [drums, bass, vocals, other] = SongPart::ALL.map(read);
    let song = [drums?, bass?, vocals?, other?];
    parts.used_now();
    let clean = clean_singing(remix, &song);
    let made = cecil_audio::remix::remixed_parts(remix, song.each_ref(), clean.as_ref())
        .map_err(|e| e.to_string())?;
    let (faults, sung) = cecil_audio::remix_faults::faults(remix, song.each_ref(), &made, words);
    Ok(Remixed {
        clashes: cecil_audio::remix_chords::clashes(remix, song.each_ref()),
        shape: cecil_audio::remix_shape::shape(&made, remix.bar()),
        made,
        faults,
        sung,
    })
}

/// The singing, cleaned where a piece of `remix` asks for it. `None` when none does.
fn clean_singing(
    remix: &SongRemix,
    [drums, _, vocals, other]: &[StereoAudio; 4],
) -> Option<StereoAudio> {
    /// Cleaned beside a cut too, so nothing changes at its edges.
    const AROUND: f64 = 0.25;
    let mut clean: Option<StereoAudio> = None;
    let rate = f64::from(vocals.sample_rate);
    for cut in cecil_audio_plan::remix_song::cuts_of(remix, SongPart::Vocals) {
        if !cut.clean {
            continue;
        }
        let at = |time: f64| ((time * rate).max(0.0) as usize).min(vocals.len());
        let span = at(cut.from - AROUND)..at(cut.from + cut.seconds * cut.speed + AROUND);
        let part = |sound: &StereoAudio| -> Stereo {
            let some = |side: &[f32]| side.get(span.clone()).unwrap_or_default().to_vec();
            let mut both = [some(&sound.left), some(&sound.right)];
            both.iter_mut()
                .for_each(|side| side.resize(span.len(), 0.0));
            both
        };
        let [left, right] = clean_voice(&part(vocals), &part(drums), &part(other));
        let clean = clean.get_or_insert_with(|| vocals.clone());
        clean.left[span.clone()].copy_from_slice(&left);
        clean.right[span.clone()].copy_from_slice(&right);
    }
    clean
}

/// Saves a remix as a song of the media library, with its parts, and answers its `src`.
pub(crate) async fn keep_remix(
    svc: &AgentService,
    doc: &Document,
    song: &Layer,
    remix: &SongRemix,
    parts: [StereoAudio; 4],
) -> Result<String, String> {
    let folder = std::env::temp_dir().join(format!("cecil-remix-{}", uuid::Uuid::new_v4()));
    let file = folder.join("remix.flac");
    let to = file.clone();
    let made = tokio::task::spawn_blocking(move || {
        write_flac(&to, &cecil_audio::remix::for_a_file(&parts)).map(|()| parts)
    });
    let made = made.await.map_err(|e| e.to_string()).and_then(|made| made);
    let imported = match made {
        Err(why) => Err(why),
        Ok(parts) => {
            let fields = crate::remix_op::record_fields(svc, song);
            let name = format!("{} (remix).flac", song.name);
            let project = Some(doc.id.clone());
            Box::pin(crate::media_import::import_media_file_with(
                svc.media(),
                &file,
                Some(&name),
                project,
                fields,
            ))
            .await
            .map(|made| (made.record, parts))
            .map_err(|e| e.to_string())
        }
    };
    let _ = std::fs::remove_dir_all(&folder);
    let (record, parts) = imported.map_err(|e| format!("the remix could not be saved: {e}"))?;
    let file = svc.media().media_path(&record.id);
    let data_dir = svc.config().data_dir.clone();
    // The layers it replaced are on the layer; the sound does not need them.
    let recipe = SongRemix {
        before: Vec::new(),
        ..remix.clone()
    };
    let kept = tokio::task::spawn_blocking(move || {
        let text = serde_json::to_vec(&recipe).map_err(|e| e.to_string())?;
        std::fs::write(crate::audio_measure::sidecar(&file, REMIX), text)
            .map_err(|e| e.to_string())?;
        let files = files_of(&data_dir, &file, None, Splitter::here(&data_dir).as_ref());
        keep(parts, &files).map_err(|e| e.to_string())
    });
    kept.await
        .map_err(|e| e.to_string())
        .and_then(|kept| kept)
        .map_err(|e| format!("the parts of the remix could not be saved: {e}"))?;
    svc.emit_event(json!({ "type": "media_imported", "projectId": doc.id, "media": &record }));
    Ok(record
        .src
        .clone()
        .unwrap_or_else(|| format!("/api/media/{}", record.id)))
}

fn write_flac(to: &Path, sound: &StereoAudio) -> Result<(), String> {
    let folder = to.parent().ok_or("no folder")?;
    let wav = folder.join("remix.wav");
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    cecil_audio::write_wav_file(&wav, sound, WavSampleFormat::Pcm16).map_err(|e| e.to_string())?;
    let made = std::process::Command::new(cecil_schema::tools::media_tool("ffmpeg"))
        .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
        .arg(&wav)
        .arg(to)
        .output()
        .map_err(|e| e.to_string())?;
    match made.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&made.stderr).trim().to_string()),
    }
}

/// What an answer says when the rough way is used, and what helps.
fn rough_words(why: &str) -> String {
    format!("The song was split the rough way, so each part keeps some of the others: {why}.")
}

/// The parts of `song` (or of a stretch of it) for a call that cannot go on without them, and
/// what to say when they are rough. `Err` says what is wrong, or to send the call again when it
/// takes longer than a call waits.
pub(crate) async fn get(
    svc: &AgentService,
    song: &Path,
    stretch: Option<Stretch>,
) -> Result<(PartFiles, Option<String>), String> {
    let rough = match good_way(svc).await {
        Ok(()) => None,
        Err(NotYet::Fetching(mb)) => {
            return Err(format!(
                "cecil is fetching the model that splits songs into their parts ({mb} MB, once): send the same call again in a minute."
            ));
        }
        Err(NotYet::Off(why) | NotYet::Failed(why)) => Some(rough_words(&why)),
    };
    let (data_dir, song) = (svc.config().data_dir.clone(), song.to_path_buf());
    let work = crate::background::spawn(async move {
        tokio::task::spawn_blocking(move || split(&data_dir, &song, stretch)).await
    });
    match tokio::time::timeout(crate::background::patience(WAIT), work).await {
        Err(_) => Err("cecil is still splitting this song into its parts: send the same call again in a minute.".into()),
        Ok(Ok(Ok(parts))) => Ok((parts?, rough)),
        Ok(Ok(Err(stopped)) | Err(stopped)) => {
            Err(format!("splitting the song into its parts stopped: {stopped}"))
        }
    }
}

/// The songs a scene plays in parts: the layer's id and the file.
fn songs(library: &MediaLibrary, scene: &Scene) -> Vec<(String, PathBuf)> {
    cecil_audio::dsp::sounding_layers(scene)
        .into_iter()
        .filter(|(layer, _)| cecil_anim::plays_in_parts(layer))
        .filter_map(|(layer, _)| {
            let file = library.media_path(&parse_media_source(&layer.src)?.id);
            file.is_file().then(|| (layer.id.clone(), file))
        })
        .collect()
}

/// Makes the model ready for scenes that play a song in parts. The answer is what to say when the
/// parts are rough for now.
async fn prepare(svc: &AgentService, scenes: &[Scene]) -> Option<String> {
    let songs: Vec<_> = scenes.iter().flat_map(|s| songs(svc.media(), s)).collect();
    if songs.is_empty() {
        return None;
    }
    if let Some(why) = songs.iter().find_map(|(_, file)| told_too_long(file)) {
        return Some(format!("song parts stop the render: {why}"));
    }
    match good_way(svc).await {
        Ok(()) => None,
        Err(NotYet::Fetching(mb)) => Some(format!(
            "song parts: cecil is fetching the model that splits songs into their parts ({mb} MB, once). A look or render before it is here, in about a minute, uses a rough split."
        )),
        Err(NotYet::Off(why) | NotYet::Failed(why)) => {
            Some(format!("song parts: {}", rough_words(&why)))
        }
    }
}

/// What a render of `scene` adds to its answer: a line of its own, or nothing.
pub(crate) async fn render_note(
    svc: &AgentService,
    format: cecil_render_gpu::export::ExportOutputFormat,
    scene: &Scene,
) -> String {
    if !format.is_video() {
        return String::new();
    }
    let note = prepare(svc, std::slice::from_ref(scene)).await;
    note.map_or_else(String::new, |note| format!("\n{note}"))
}

/// What the receipt says about songs this edit starts to play in parts. It also starts splitting
/// them, so the next look or render does not wait for it.
pub(crate) async fn notes(
    svc: &AgentService,
    before: &Document,
    after: &Document,
) -> Option<String> {
    let in_parts = |doc: &Document| -> Vec<(String, PathBuf)> {
        let scenes = doc.scenes.iter();
        scenes.flat_map(|scene| songs(svc.media(), scene)).collect()
    };
    let mut new = in_parts(after);
    if new.is_empty() || svc.is_dry_run() {
        return None;
    }
    let known = in_parts(before);
    new.retain(|song| !known.contains(song));
    if new.is_empty() {
        return None;
    }
    let note = prepare(svc, &after.scenes).await;
    if !crate::background::ends_with_call() {
        drop(split_later(
            svc.media(),
            new.into_iter().map(|(_, file)| file).collect(),
        ));
    }
    note
}

/// The part files of the song `src` when they are kept. When not, they are made after this call,
/// with the model fetched first if it is not here.
pub(crate) async fn kept_or_later(svc: &AgentService, src: &str) -> Option<PartFiles> {
    let file = svc.media().media_path(&parse_media_source(src)?.id);
    let parts = kept(&svc.config().data_dir, &file);
    if parts.is_none() && file.is_file() && !svc.is_dry_run() {
        let _ = good_way(svc).await;
        if !crate::background::ends_with_call() {
            drop(split_later(svc.media(), vec![file]));
        }
    }
    parts
}

fn data_dir_of(library: &MediaLibrary) -> PathBuf {
    let folder = library.media_root().parent();
    folder.unwrap_or(Path::new(".")).to_path_buf()
}

/// The parts of `song` as the mixer plays them, split now when they are not kept.
pub(crate) fn sound(
    library: &MediaLibrary,
    song: &Path,
    cache: &DecodedClipCache,
) -> Result<ExternalStemBuffers, String> {
    decoded(&split(&data_dir_of(library), song, None)?, cache)
}

/// [`sound`] when the parts are kept already.
pub(crate) fn kept_sound(
    library: &MediaLibrary,
    song: &Path,
    cache: &DecodedClipCache,
) -> Result<Option<ExternalStemBuffers>, String> {
    let parts = kept(&data_dir_of(library), song);
    parts.map(|parts| decoded(&parts, cache)).transpose()
}

fn decoded(parts: &PartFiles, cache: &DecodedClipCache) -> Result<ExternalStemBuffers, String> {
    ExternalStemBuffers::from_paths(
        &parts.of(SongPart::Vocals),
        &parts.of(SongPart::Drums),
        &parts.of(SongPart::Bass),
        &parts.of(SongPart::Other),
        cache,
    )
    .map_err(|e| e.to_string())
}

/// The songs a scene plays in parts that are not made yet, for a player that cannot wait.
pub fn not_split_yet(library: &MediaLibrary, scene: &Scene) -> Vec<PathBuf> {
    let data_dir = data_dir_of(library);
    let mut files: Vec<PathBuf> = songs(library, scene).into_iter().map(|(_, f)| f).collect();
    files.retain(|file| kept(&data_dir, file).is_none());
    files
}

/// Splits songs one after the other on a thread of its own, behind everything else. The thread
/// ends with what went wrong.
pub fn split_later(
    library: &MediaLibrary,
    songs: Vec<PathBuf>,
) -> std::io::Result<JoinHandle<Vec<String>>> {
    let data_dir = data_dir_of(library);
    let thread = std::thread::Builder::new().name("cecil-song-parts".to_string());
    thread.spawn(move || {
        crate::background::lower_thread_priority();
        let failed = songs
            .iter()
            .filter_map(|song| split(&data_dir, song, None).err());
        failed
            .map(|why| format!("A song could not be split into its parts: {why}"))
            .collect()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_support::{TempWorkspace, create_sample_project, edit_call};

    /// Two seconds of a low tone with a click every half second.
    pub(crate) fn write_song(file: &Path, seconds: usize) {
        let side: Vec<f32> = (0..SONG_RATE as usize * seconds)
            .map(|i| {
                let low = (i as f32 * 80.0 * std::f32::consts::TAU / SONG_RATE as f32).sin();
                let click = i % (SONG_RATE as usize / 2) < 200;
                0.3 * low + if click && i % 2 == 0 { 0.5 } else { 0.0 }
            })
            .collect();
        let sound = StereoAudio::new(side.clone(), side, SONG_RATE, SONG_RATE, 2);
        cecil_audio::write_wav_file(file, &sound, WavSampleFormat::Pcm16).expect("song");
    }

    /// The cache lets go of the parts of `song`.
    pub(crate) fn forget(data_dir: &Path, song: &Path) {
        std::fs::remove_dir_all(kept(data_dir, song).expect("kept").folder).expect("removed");
    }

    #[test]
    fn a_song_is_split_once_and_again_when_its_file_changes() {
        let ws = TempWorkspace::new("song-parts");
        let song = ws.dir.join("song.wav");
        write_song(&song, 2);
        assert!(kept(&ws.dir, &song).is_none());
        let first = split(&ws.dir, &song, None).expect("split");
        let made = |parts: &PartFiles| {
            let file = std::fs::metadata(parts.of(SongPart::Bass)).expect("bass");
            file.modified().expect("time")
        };
        let when = made(&first);
        assert_eq!(made(&split(&ws.dir, &song, None).expect("kept")), when);
        write_song(&song, 1);
        assert!(kept(&ws.dir, &song).is_none(), "another song now");
        let second = split(&ws.dir, &song, None).expect("split again");
        assert_ne!(second.folder, first.folder);
        // What is not a song leaves nothing behind.
        std::fs::write(&song, "no sound").expect("text");
        assert!(split(&ws.dir, &song, None).is_err());
        let folders = std::fs::read_dir(first.folder.parent().expect("stems")).expect("stems");
        assert_eq!(folders.count(), 2);
    }

    /// 20 s longer than cecil splits, and silent.
    fn write_long_song(song: &Path) {
        let quiet = vec![0.0; 100 * (MAX_SECONDS + 20)];
        let sound = StereoAudio::new(quiet.clone(), quiet, 100, 100, 2);
        cecil_audio::write_wav_file(song, &sound, WavSampleFormat::Pcm16).expect("song");
    }

    #[test]
    fn a_long_file_is_only_split_a_stretch_at_a_time() {
        let ws = TempWorkspace::new("song-parts-long");
        let song = ws.dir.join("evening.wav");
        write_long_song(&song);
        let refused = split(&ws.dir, &song, None).err().expect("too long");
        assert!(refused.contains("up to 10 minutes"), "{refused}");
        assert!(!CachePruner::new(&ws.dir).stems_dir().exists());
        let end = MAX_SECONDS as f64 + 10.0;
        let parts = split(&ws.dir, &song, Some((end, end + 2.0))).expect("two seconds");
        let voice = cecil_audio::probe_audio_file(&parts.of(SongPart::Vocals)).expect("voice");
        assert_eq!(voice.duration_seconds, Some(2.0));
    }

    #[tokio::test]
    async fn an_edit_that_plays_a_song_in_parts_splits_it_and_says_how() {
        let ws = TempWorkspace::new("stem-mix-note");
        let svc = ws.service();
        let id = "0123abcd-0000-4000-8000-0000000050a6.wav";
        let song = svc.media().media_path(id);
        std::fs::create_dir_all(song.parent().expect("media")).expect("media");
        write_song(&song, 2);
        let pid = create_sample_project(&svc, "Parts").await;
        let edit = |op: serde_json::Value| edit_call(&svc, json!({ "project": pid, "ops": [op] }));
        let properties =
            json!({ "src": format!("/api/media/{id}"), "stemMix": { "drumsDb": -60 } });
        let made = Box::pin(edit(json!({
            "op": "add_layer", "layerType": "audio", "name": "Song", "properties": properties
        })))
        .await;
        assert!(made.ok, "{}", made.text);
        assert!(
            made.text
                .contains("song parts: The song was split the rough way"),
            "{}",
            made.text
        );
        // The split runs behind everything else, so a busy computer takes its time.
        for _ in 0..1_200 {
            if kept(&ws.dir, &song).is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(kept(&ws.dir, &song).is_some(), "split after the edit");
        let quieter =
            json!({ "op": "update_layer", "layer": "Song", "properties": { "volume": 0.5 } });
        let again = Box::pin(edit(quieter)).await;
        assert!(
            again.ok && !again.text.contains("rough"),
            "said once: {}",
            again.text
        );
        // One part stops for a stretch: the answer says it, and the sound of the video has it.
        let sound = async || {
            let saved = svc.store().get_project_readonly(&pid).await;
            let scene = saved.expect("read").expect("project").document.scenes[0].clone();
            let cache = DecodedClipCache::default();
            let mut heard = crate::stage_media::scene_sound(svc.media(), &scene, &cache);
            heard.mixer.render_all(2.0).left
        };
        let recorded =
            json!({ "op": "update_layer", "layer": "Song", "properties": { "stemMix": null } });
        assert!(Box::pin(edit(recorded)).await.ok);
        let whole = sound().await;
        let mix = json!({ "op": "mix_song", "layer": "Song", "from": 0.8, "to": 1.3,
            "lanes": { "drums": 0, "other": 0, "vocals": 0 }, "why": "The screen goes dark here" });
        let mixed = Box::pin(edit(mix)).await;
        let line =
            "drums off, other off, vocals off from 0.8 s to 1.3 s: The screen goes dark here";
        assert!(mixed.ok && mixed.text.contains(line), "{}", mixed.text);
        let mixed = sound().await;
        // How much jumps from one sample to the next is the clicks, over the low tone's own.
        let clicks = |sound: &[f32], from: usize| -> f32 {
            let part = &sound[from * 48..(from + 40) * 48];
            let low_tone = 0.5 * 0.3 * 4.0 * 80.0 * 0.04;
            part.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>() - low_tone
        };
        assert!(
            clicks(&mixed, 990) < clicks(&whole, 990) * 0.1,
            "off at 1 s"
        );
        for at in [490, 1_490] {
            let changed = (clicks(&mixed, at) / clicks(&whole, at) - 1.0).abs();
            assert!(changed < 0.01, "as recorded at {at} ms: {changed}");
        }
        write_long_song(&song);
        let saved = svc.store().get_project_readonly(&pid).await;
        let scenes = saved
            .expect("read")
            .expect("project")
            .document
            .scenes
            .clone();
        let note = prepare(&svc, &scenes).await.expect("a note");
        assert!(note.starts_with("song parts stop the render: "), "{note}");
    }
}
