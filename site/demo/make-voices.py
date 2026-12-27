# /// script
# dependencies = ["kokoro-onnx", "soundfile"]
# ///
"""Records the voice notes of the demo chat with Kokoro (Apache 2.0). Usage:
node -e "import('./demo/chat.mjs').then(m=>console.log(JSON.stringify(m.chats)))" | uv run demo/make-voices.py MODELS_DIR
"""
import json, pathlib, subprocess, sys
import soundfile
from kokoro_onnx import Kokoro

models, assets = pathlib.Path(sys.argv[1]), pathlib.Path(__file__).parent / "assets"
kokoro = Kokoro(str(models / "kokoro-v1.0.int8.onnx"), str(models / "voices-v1.0.bin"))
for lang, chat in json.load(sys.stdin).items():
    for name, note in chat["voices"].items():
        samples, rate = kokoro.create(note["text"], voice=note["voice"], speed=1.0, lang=note["lang"])
        wav = assets / "voice.wav"
        soundfile.write(wav, samples, rate)
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", wav, "-c:a", "libopus", "-b:a", "28k", assets / f"{name}.{lang}.ogg"], check=True)
        wav.unlink()
        print(lang, name, round(len(samples) / rate, 1), "s")
