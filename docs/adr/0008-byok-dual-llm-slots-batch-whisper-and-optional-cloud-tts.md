# Dual BYOK LLM slots, batch Whisper STT, and optional Cloud TTS

In v1, the **Owner** configures two separate BYOK LLM slots—a **Fast/Router** slot for tool-calling **Router** decisions and a **Vision/Computer Use** slot for **Tier** 4 **Computer Use**—so low-latency routing and high-capability multimodal grounding can use different models. Both slots run through `litellm-core`, supporting aggregators such as OpenRouter as well as direct provider APIs (Gemini, OpenAI, Claude, and custom OpenAI-compatible endpoints).

For Cloud STT, v1 ships `Whisper-large-v3-turbo` via **Groq** and **OpenAI** using batch transcription (sending the complete captured audio buffer after Rust VAD detects end-of-speech, rather than streaming WebSocket STT). Local offline **Piper TTS** remains the default zero-cost voice output, while **OpenAI TTS** and **ElevenLabs** are included in v1 as optional BYOK Cloud TTS adapters.
