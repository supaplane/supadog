#!/usr/bin/env python3
"""Draw supadog's two sounds from sine waves. Run it again only to change them."""
import math, pathlib, struct, wave

RATE = 44100
OUT = pathlib.Path(__file__).resolve().parent.parent / "crates/supadog-gpui/assets/sounds"


def note(freq, start, length, level):
    """A soft wooden tap: a fundamental and two quick partials."""
    parts = [(1.0, 1.0, 9.0), (3.93, 0.22, 26.0), (9.2, 0.06, 60.0)]
    def at(t):
        t -= start
        if t < 0 or t > length:
            return 0.0
        attack = min(t / 0.004, 1.0)
        release = min((length - t) / 0.03, 1.0)
        tone = sum(a * math.exp(-d * t) * math.sin(math.tau * freq * m * t) for m, a, d in parts)
        return level * attack * release * tone
    return at


def write(name, seconds, notes):
    frames = [sum(n(i / RATE) for n in notes) for i in range(int(seconds * RATE))]
    with wave.open(str(OUT / name), "wb") as f:
        f.setnchannels(1)
        f.setsampwidth(2)
        f.setframerate(RATE)
        f.writeframes(b"".join(struct.pack("<h", int(max(-1, min(1, v)) * 32767)) for v in frames))


# Something was cleaned: up a fifth.
write("done.wav", 0.55, [note(523.25, 0, 0.4, 0.34), note(783.99, 0.09, 0.45, 0.3)])
# Memory just became critical: twice, low.
write("alert.wav", 0.6, [note(311.13, 0, 0.35, 0.4), note(261.63, 0.17, 0.42, 0.4)])
