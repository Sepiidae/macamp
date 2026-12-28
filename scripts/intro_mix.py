#!/usr/bin/env python3
"""Mix RustyAmp's intro clip: a synthesized power-chord riff with the spoken line on top.

    intro_mix.py <voice.wav> <out.wav>

Everything here is generated (Karplus-Strong plucked strings through a soft-clip
"amp"); the voice comes from espeak-ng (see make_intro.sh). Standard library only.
"""
import math, random, struct, sys, wave

SR = 44100
random.seed(7)

def pluck(freq, dur, damp=0.996, bright=0.5):
    """Karplus-Strong string."""
    n = int(SR / freq)
    buf = [random.uniform(-1, 1) for _ in range(n)]
    # soften the excitation a little
    for i in range(1, n):
        buf[i] = bright * buf[i] + (1 - bright) * buf[i - 1]
    out, i = [], 0
    for _ in range(int(SR * dur)):
        a = buf[i % n]
        b = buf[(i + 1) % n]
        buf[i % n] = damp * 0.5 * (a + b)
        out.append(a)
        i += 1
    return out

def power_chord(root, dur, mute=False):
    """Root, fifth and octave through a soft-clipping amp."""
    damp = 0.985 if mute else 0.9975
    notes = [pluck(root, dur, damp), pluck(root * 1.4983, dur, damp), pluck(root * 2, dur, damp, 0.6)]
    mix = [sum(v) / 3 for v in zip(*notes)]
    drive = 6.0 if not mute else 4.0
    out = [math.tanh(drive * s) * 0.55 for s in mix]
    # gentle fade at the end of each hit so notes don't click
    f = min(len(out), int(0.01 * SR))
    for k in range(f):
        out[-1 - k] *= k / f
    return out

def place(track, clip, at, gain=1.0):
    start = int(at * SR)
    need = start + len(clip)
    if len(track) < need:
        track.extend([0.0] * (need - len(track)))
    for k, s in enumerate(clip):
        track[start + k] += s * gain

def lowpass(x, a=0.35):
    y, p = [], 0.0
    for s in x:
        p += a * (s - p)
        y.append(p)
    return y

E2, G2, A2, B2, D3 = 82.41, 98.00, 110.00, 123.47, 146.83
beat = 60 / 150 / 2  # eighth notes at 150 bpm

track = []
riff = [  # (time in eighths, root, length in eighths, muted)
    (0, E2, 1, True), (1, E2, 1, True), (2, G2, 1, False), (3, E2, 1, True),
    (4, A2, 1, False), (5, E2, 1, True), (6, B2, 1, False), (7, D3, 1, False),
    (8, E2, 10, False),  # ring out under the voice
]
for t, root, length, mute in riff:
    place(track, power_chord(root, length * beat + 0.05, mute), t * beat, 0.8)

# voice: espeak-ng output, resampled to 44.1 kHz
with wave.open(sys.argv[1]) as w:
    vsr, raw = w.getframerate(), w.readframes(w.getnframes())
v = [s / 32768 for s in struct.unpack(f"<{len(raw)//2}h", raw)]
voice = [v[min(int(i * vsr / SR), len(v) - 1)] for i in range(int(len(v) * SR / vsr))]
voice = lowpass(voice, 0.6)
# trim leading silence
lead = next((i for i, s in enumerate(voice) if abs(s) > 0.02), 0)
voice = voice[lead:]
# a little slap-back echo for that late-90s radio feel
echo = [0.0] * len(voice)
d = int(0.11 * SR)
for i in range(d, len(voice)):
    echo[i] = voice[i - d] * 0.3
voice = [a + b for a, b in zip(voice, echo)]
vpeak = max(abs(s) for s in voice) or 1
voice = [s / vpeak for s in voice]
gpeak = max(abs(s) for s in track) or 1
guitar = [s / gpeak * 0.7 for s in track]
vtrack = []
place(vtrack, voice, 8 * beat + 0.12)
n = max(len(guitar), len(vtrack))
guitar += [0.0] * (n - len(guitar))
vtrack += [0.0] * (n - len(vtrack))

# duck the guitar while the voice speaks (fast attack, slow release)
env, e = [], 0.0
for s in vtrack:
    x = abs(s)
    e = x if x > e else e * 0.99985
    env.append(e)
track = [g * (1 - 0.8 * min(1.0, en * 3)) + v for g, v, en in zip(guitar, vtrack, env)]
peak = max(abs(s) for s in track) or 1
track = [s / peak * 0.89 for s in track]
tail = int(0.4 * SR)
track += [0.0] * tail

with wave.open(sys.argv[2], "w") as w:
    w.setnchannels(1)
    w.setsampwidth(2)
    w.setframerate(SR)
    w.writeframes(b"".join(struct.pack("<h", int(max(-1, min(1, s)) * 32767)) for s in track))
