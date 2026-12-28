const int minBitrate = 500000;
const int maxBitrate = 10000000;

/// The highest VBR encoder effort, and the one suggested for live calls. The core
/// limits what it is given to the same maximum.
const int maxVbrEffort = 6;
const int recommendedVbrEffort = 2;

/// The volumes of a call, for the output and the input, in decibels.
const double minCallVolume = -15.0;
const double maxCallVolume = 15.0;

/// The volume of sound effects, in decibels.
const double minSoundVolume = -20.0;
const double maxSoundVolume = 20.0;

const double minInputSensitivity = -16.0;
const double maxInputSensitivity = 50.0;

/// Peers refuse audio with fewer or more bits. The core limits what it is given
/// to the same range.
const double minResidualBits = 2.0;
const double maxResidualBits = 8.0;

/// Brings a stored number within the limits of the control that shows it.
/// Another program can have stored anything, and the core uses a volume as it
/// is given.
double withinLimits(double stored, double min, double max,
        {required double ifNaN}) =>
    stored.isNaN ? ifNaN : stored.clamp(min, max);
