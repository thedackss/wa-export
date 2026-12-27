"""
OpenAI-compatible Whisper transcription server for a computer with an NVIDIA GPU.

Exposes:
  GET  /health
  POST /v1/audio/transcriptions   (multipart form: file, model, language, response_format)

Run directly:
  pip install -r requirements.txt
  python server.py

Or with Docker + NVIDIA GPU:
  docker compose up --build
"""

import os
import tempfile
from typing import Optional

from fastapi import Depends, FastAPI, File, Form, Header, HTTPException, UploadFile
from fastapi.responses import JSONResponse, PlainTextResponse
from faster_whisper import WhisperModel
import uvicorn

HOST = os.getenv("HOST", "0.0.0.0")
PORT = int(os.getenv("PORT", "8000"))
DEFAULT_MODEL = os.getenv("WHISPER_MODEL", "large-v3-turbo")
DEVICE = os.getenv("WHISPER_DEVICE", "cuda")  # "cuda", "cpu", or "auto"
COMPUTE_TYPE = os.getenv("WHISPER_COMPUTE_TYPE", "float16" if DEVICE == "cuda" else "int8")
API_KEY = os.getenv("TRANSCRIBE_API_KEY", "").strip()

app = FastAPI(title="WhatsApp Export Whisper Server", version="1.0.0")

_loaded_models: dict[str, WhisperModel] = {}


def get_model(model_name: str) -> WhisperModel:
    # Map standard OpenAI/Groq aliases to faster-whisper model names
    aliases = {
        "whisper-1": DEFAULT_MODEL,
        "whisper-large-v3-turbo": "large-v3-turbo",
        "whisper-large-v3": "large-v3",
    }
    resolved = aliases.get(model_name, model_name or DEFAULT_MODEL)
    if resolved not in _loaded_models:
        print(f"[whisper-server] Loading model '{resolved}' on {DEVICE} ({COMPUTE_TYPE})...")
        _loaded_models[resolved] = WhisperModel(
            resolved,
            device=DEVICE,
            compute_type=COMPUTE_TYPE,
        )
        print(f"[whisper-server] Model '{resolved}' ready.")
    return _loaded_models[resolved]


def verify_auth(authorization: Optional[str] = Header(default=None)) -> None:
    if not API_KEY:
        return
    expected = f"Bearer {API_KEY}"
    if authorization != expected:
        raise HTTPException(status_code=401, detail="Invalid or missing Bearer token")


@app.on_event("startup")
def preload_default_model() -> None:
    if os.getenv("PRELOAD_MODEL", "true").lower() in ("1", "true", "yes"):
        get_model(DEFAULT_MODEL)


@app.get("/health")
def health() -> dict:
    return {
        "status": "ok",
        "device": DEVICE,
        "compute_type": COMPUTE_TYPE,
        "default_model": DEFAULT_MODEL,
        "loaded_models": list(_loaded_models.keys()),
    }


@app.post("/v1/audio/transcriptions", dependencies=[Depends(verify_auth)])
async def transcribe(
    file: UploadFile = File(...),
    model: str = Form(DEFAULT_MODEL),
    language: Optional[str] = Form(None),
    response_format: str = Form("verbose_json"),
):
    suffix = os.path.splitext(file.filename or "audio.mp3")[1] or ".mp3"
    with tempfile.NamedTemporaryFile(delete=False, suffix=suffix) as tmp:
        content = await file.read()
        tmp.write(content)
        tmp_path = tmp.name

    try:
        whisper = get_model(model)
        segments_iter, info = whisper.transcribe(
            tmp_path,
            language=language or None,
            vad_filter=True,
            beam_size=5,
        )
        segments = []
        texts = []
        for idx, seg in enumerate(segments_iter):
            seg_text = seg.text.strip()
            if seg_text:
                texts.append(seg_text)
            segments.append(
                {
                    "id": idx,
                    "start": round(seg.start, 2),
                    "end": round(seg.end, 2),
                    "text": seg_text,
                }
            )

        full_text = " ".join(texts).strip()
        if response_format == "text":
            return PlainTextResponse(full_text)
        if response_format == "json":
            return JSONResponse({"text": full_text})

        return JSONResponse(
            {
                "task": "transcribe",
                "language": getattr(info, "language", language),
                "duration": round(getattr(info, "duration", 0.0), 2),
                "text": full_text,
                "segments": segments,
            }
        )
    finally:
        try:
            os.remove(tmp_path)
        except OSError:
            pass


if __name__ == "__main__":
    uvicorn.run(app, host=HOST, port=PORT)
