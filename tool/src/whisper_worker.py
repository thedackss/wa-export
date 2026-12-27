"""Transcribes the files that arrive on stdin, one JSON per line, and answers on stdout.

Keeps the model loaded between files: loading it takes longer than most voice notes.
"""
import json
import subprocess
import sys


def load(model, device):
    from faster_whisper import WhisperModel

    if device == "cpu":
        return WhisperModel(model, device="cpu", compute_type="int8")
    import numpy

    loaded = WhisperModel(model, device="cuda", compute_type="float16")
    # The libraries of the graphics card are only used, and fail, when it has to work
    list(loaded.transcribe(numpy.zeros(16000, numpy.float32), language="en")[0])
    return loaded


def graphics_card_works(model):
    import ctranslate2

    if ctranslate2.get_cuda_device_count() == 0:
        return False
    # In another process, because missing libraries can end it without an exception
    try:
        probe = [sys.executable, __file__, model, "--probe"]
        return subprocess.run(probe, capture_output=True, timeout=180).returncode == 0
    except subprocess.TimeoutExpired:
        return False


def has_audio(path):
    import av

    with av.open(path) as container:
        return bool(container.streams.audio)


def answer(**fields):
    print(json.dumps(fields), flush=True)


model = sys.argv[1]
if "--probe" in sys.argv:
    load(model, "cuda")
    sys.exit(0)
try:
    device = "cuda" if graphics_card_works(model) else "cpu"
    whisper = load(model, device)
except Exception as error:
    answer(error=f"{type(error).__name__}: {error}")
    sys.exit(1)
answer(device=device)

for line in sys.stdin:
    request = json.loads(line)
    try:
        if not has_audio(request["path"]):
            answer(text=None)
            continue
        segments, info = whisper.transcribe(request["path"], language=request["language"], vad_filter=True)
        answer(text=" ".join(s.text.strip() for s in segments).strip(), language=info.language)
    except Exception as error:
        answer(error=f"{type(error).__name__}: {error}")
