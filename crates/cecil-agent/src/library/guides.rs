//! The skill's guides that `library {topic:"guide", name}` answers as they are written.

macro_rules! guides {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!("../../../../skills/cecil/references/", $name, ".md")))),*]
    };
}

/// Name and text.
pub(super) const GUIDES: &[(&str, &str)] = guides![
    "any-effect",
    "behaviors",
    "blind-row",
    "blur",
    "building-blocks",
    "captions-beats-sequences",
    "check-and-look",
    "clips",
    "color",
    "controls",
    "copy-effect",
    "critique",
    "cutout",
    "dashboard",
    "drawing",
    "edits",
    "effects",
    "fire",
    "footage",
    "ideas",
    "inspire",
    "lettering",
    "light",
    "lines",
    "loops",
    "match-cuts",
    "media",
    "mixing",
    "motion",
    "moves",
    "needs",
    "particles",
    "pictures",
    "render",
    "rive",
    "screens",
    "script-3d",
    "script-layers",
    "sound",
    "sound-library",
    "soundtrack",
    "spine",
    "stops",
    "storyboard",
    "taste",
    "techniques",
    "tilt",
    "viewer",
    "workspace",
];

pub(super) fn guide_names() -> Vec<&'static str> {
    GUIDES.iter().map(|guide| guide.0).collect()
}
