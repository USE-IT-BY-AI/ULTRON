# v1 is cloud-required, BYOK-only, aimed at power users

Although the product vision is model-agnostic with local models, v1 requires cloud LLM and STT providers using the user's own API keys, with no hosted service or subscription. Local models are too weak for Computer Use today, and a hosted service would mean running a backend, billing, and custody of users' voice data. The consequence is that v1's real audience is power users and developers, not the general public. A custom OpenAI-compatible base URL is exposed without official support; official local STT/LLM support is deferred to v2.
