const int minBitrate = 500000;
const int maxBitrate = 10000000;

/// The highest VBR encoder effort, and the one suggested for live calls. The core
/// limits what it is given to the same maximum.
const int maxVbrEffort = 6;
const int recommendedVbrEffort = 2;
