use openutau_core::ustx::PartId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocRevision(pub i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImpactKind {
    /// The command touches no render-relevant state.
    None,
    /// One part's structure changed (notes, phonemes, grouping).
    Part,
    /// Curve points of one part changed.
    Curves,
    /// Only mix parameters changed (volume, pan, mute, fx).
    Mix,
    /// A track's configuration changed (singer, renderer, expressions).
    Track,
    /// Project-level change (time axis, project expressions); everything is affected.
    Project,
}

/// The blast radius a command declares, driving snapshot invalidation.
#[derive(Clone, Debug, PartialEq)]
pub struct ImpactSet {
    pub kind: ImpactKind,
    pub part: Option<PartId>,
    pub track_no: Option<usize>,
    pub curve_abbrs: Vec<String>,
}

impl ImpactSet {
    pub fn all() -> Self {
        Self::of(ImpactKind::Project)
    }

    pub fn none() -> Self {
        Self::of(ImpactKind::None)
    }

    pub fn mix_only() -> Self {
        Self::of(ImpactKind::Mix)
    }

    pub fn part_of(part: PartId) -> Self {
        Self { part: Some(part), ..Self::of(ImpactKind::Part) }
    }

    pub fn curves_of(part: PartId, abbrs: &[&str]) -> Self {
        Self { part: Some(part), curve_abbrs: abbrs.iter().map(|a| a.to_string()).collect(), ..Self::of(ImpactKind::Curves) }
    }

    pub fn track_of(track_no: usize) -> Self {
        Self { track_no: Some(track_no), ..Self::of(ImpactKind::Track) }
    }

    fn of(kind: ImpactKind) -> Self {
        Self { kind, part: None, track_no: None, curve_abbrs: Vec::new() }
    }
}
