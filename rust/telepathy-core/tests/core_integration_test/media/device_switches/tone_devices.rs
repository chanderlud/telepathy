use crate::harness::{DEFAULT_SAMPLE_RATE, EventLog, OutputOpenGate};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{
    AudioDeviceInfo, AudioDeviceList, AudioHost, DeviceDirection, DeviceError,
};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_audio::processor::{AudioInput, AudioOutput};
use tokio::sync::Notify;
use tokio::time::timeout;

pub(in crate::media) const HEADSET: &str = "bluetooth-headset";
pub(in crate::media) const HEADSET_RATE: u32 = 16_000;
pub(in crate::media) const TONE_HZ: f64 = 440.0;

const HEADSET_OUTPUT_RATE: u32 = 32_000;

type DeviceLog = EventLog<(Option<String>, u32)>;

#[derive(Clone)]
pub(in crate::media) struct ToneDevices {
    pub(in crate::media) headset_rate: u32,
    pub(in crate::media) default_pitch: f64,
    pub(in crate::media) headset_pitch: f64,
    pub(in crate::media) headset_is_default: Arc<AtomicBool>,
    pub(in crate::media) queries: DeviceLog,
    pub(in crate::media) opened_inputs: DeviceLog,
    pub(in crate::media) query_gate: Option<OutputOpenGate>,
    pub(in crate::media) headset_output_gate: Option<OutputOpenGate>,
    pub(in crate::media) speaker: EventLog<Playback>,
    pub(in crate::media) headphones: EventLog<Playback>,
}

impl Default for ToneDevices {
    fn default() -> Self {
        Self {
            headset_rate: HEADSET_RATE,
            default_pitch: TONE_HZ,
            headset_pitch: TONE_HZ,
            headset_is_default: Default::default(),
            queries: Default::default(),
            opened_inputs: Default::default(),
            query_gate: None,
            headset_output_gate: None,
            speaker: Default::default(),
            headphones: Default::default(),
        }
    }
}

impl ToneDevices {
    fn input_is_headset(&self, device: Option<&str>) -> Result<bool, DeviceError> {
        match device {
            None => Ok(self.headset_is_default.load(Relaxed)),
            Some(HEADSET) => Ok(true),
            Some(id) => Err(DeviceError::DeviceNotFound {
                direction: DeviceDirection::Input,
                id: id.into(),
            }),
        }
    }
}

impl AudioHost for ToneDevices {
    type InputStream = ();
    type OutputStream = ();

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        let headset = AudioDeviceInfo {
            name: "Headset".into(),
            id: HEADSET.into(),
        };
        Ok(AudioDeviceList {
            input_devices: vec![headset.clone()],
            output_devices: vec![headset],
        })
    }

    fn input_sample_rate(&self, device: Option<&str>) -> Result<u32, DeviceError> {
        if let Some(gate) = &self.query_gate {
            gate.wait();
        }
        let rate = if self.input_is_headset(device)? {
            self.headset_rate
        } else {
            DEFAULT_SAMPLE_RATE
        };
        self.queries.record((device.map(str::to_owned), rate));
        Ok(rate)
    }

    fn open_input(
        &self,
        device: Option<&str>,
        _: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, ()), DeviceError> {
        let (rate, pitch) = if self.input_is_headset(device)? {
            (self.headset_rate, self.headset_pitch)
        } else {
            (DEFAULT_SAMPLE_RATE, self.default_pitch)
        };
        self.opened_inputs.record((device.map(str::to_owned), rate));
        Ok((
            Tone {
                rate,
                pitch,
                index: 0,
            },
            rate,
            (),
        ))
    }

    fn open_output(
        &self,
        device: Option<&str>,
        _: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, ()), DeviceError> {
        let (target, rate) = match device {
            None => (&self.speaker, DEFAULT_SAMPLE_RATE),
            Some(HEADSET) => {
                if let Some(gate) = &self.headset_output_gate {
                    gate.wait();
                }
                (&self.headphones, HEADSET_OUTPUT_RATE)
            }
            Some(id) => {
                return Err(DeviceError::DeviceNotFound {
                    direction: DeviceDirection::Output,
                    id: id.into(),
                });
            }
        };
        let playback = Playback {
            rate,
            chunks: Default::default(),
            written: Default::default(),
        };
        target.record(playback.clone());
        Ok((playback, rate, ()))
    }
}

struct Tone {
    rate: u32,
    pitch: f64,
    index: u64,
}

impl AudioInput for Tone {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, telepathy_audio::Error> {
        std::thread::sleep(Duration::from_secs_f64(dst.len() as f64 / self.rate as f64));
        for sample in dst.iter_mut() {
            let seconds = self.index as f64 / self.rate as f64;
            *sample = (0.4 * (std::f64::consts::TAU * self.pitch * seconds).sin()) as f32;
            self.index += 1;
        }
        Ok(dst.len())
    }
}

#[derive(Clone, Debug)]
pub(in crate::media) struct Playback {
    rate: u32,
    chunks: Arc<Mutex<Vec<(usize, usize)>>>,
    written: Arc<Notify>,
}

impl Playback {
    pub(in crate::media) fn mark(&self) -> usize {
        self.chunks.lock().unwrap().len()
    }

    pub(in crate::media) async fn expect_pitch(&self, after: usize, expected: f64) {
        self.expect_pitch_from(after, &[expected]).await;
    }

    pub(in crate::media) async fn expect_pitch_from(
        &self,
        after: usize,
        candidates: &[f64],
    ) -> f64 {
        let mut position = after;
        let mut measured = None;
        let mut previous_match = None;
        timeout(Duration::from_secs(30), async {
            loop {
                let next = {
                    let chunks = self.chunks.lock().unwrap();
                    let mut crossings = 0;
                    let mut samples = 0;
                    chunks[position..].iter().enumerate().find_map(
                        |(offset, &(chunk_crossings, chunk_samples))| {
                            crossings += chunk_crossings;
                            samples += chunk_samples;
                            (samples >= self.rate as usize / 5).then(|| {
                                (
                                    position + offset + 1,
                                    crossings as f64 * self.rate as f64 / (2.0 * samples as f64),
                                )
                            })
                        },
                    )
                };
                if let Some((next_position, pitch)) = next {
                    position = next_position;
                    measured = Some(pitch);
                    let matching = candidates
                        .iter()
                        .copied()
                        .find(|hz| (pitch - hz).abs() < 45.0);
                    if let Some(hz) = matching
                        && matching == previous_match
                    {
                        return hz;
                    }
                    previous_match = matching;
                } else {
                    self.written.notified().await;
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!("expected sustained pitch in {candidates:?} Hz, measured {measured:?} Hz")
        })
    }
}

impl AudioOutput for Playback {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, telepathy_audio::Error> {
        let crossings = samples
            .windows(2)
            .filter(|pair| (pair[0] < 0.0) != (pair[1] < 0.0))
            .count();
        self.chunks.lock().unwrap().push((crossings, samples.len()));
        self.written.notify_one();
        Ok(0)
    }
}

pub(in crate::media) async fn recording(outputs: &EventLog<Playback>, index: usize) -> Playback {
    assert!(
        outputs.wait_for_len(index + 1).await,
        "expected speaker {index} to open"
    );
    outputs.snapshot()[index].clone()
}

pub(in crate::media) async fn driver_entered(gate: &OutputOpenGate) {
    let gate = gate.clone();
    tokio::task::spawn_blocking(move || gate.wait_until_entered())
        .await
        .unwrap();
}
