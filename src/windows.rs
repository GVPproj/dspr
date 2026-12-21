//! Windows in the stimulus timebase. Callers validate positive sizes and hop.
use std::ops::Range;

/// Include the final short window(s); estimators requiring full support must
/// explicitly discard them, never pad them with zeros.
pub(crate) fn ranges(
    frames: Range<usize>,
    window: usize,
    hop: usize,
) -> impl Iterator<Item = Range<usize>> {
    let end = frames.end;
    frames
        .step_by(hop)
        .map(move |start| start..start.saturating_add(window).min(end))
}
