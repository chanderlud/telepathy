/// Converts a gain in decibels to a linear multiplier.
pub fn db_to_multiplier(db: f32) -> f32 {
    10_f32.powf(db / 20_f32)
}

/// Returns the gain of a level in decibels, or `None` if either is not finite. An infinite
/// gain turns every sample into full-scale noise.
pub fn finite_gain(db: f32) -> Option<f32> {
    let gain = db_to_multiplier(db);
    (db.is_finite() && gain.is_finite()).then_some(gain)
}
