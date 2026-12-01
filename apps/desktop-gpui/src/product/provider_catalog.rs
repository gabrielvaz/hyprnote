//! Provider catalogs from `settings/ai/{stt,llm}/shared.tsx`, in shipping's sorted order.

pub struct ProviderInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub badge: Option<&'static str>,
    pub base_url: &'static str,
    pub needs_base_url: bool,
    pub needs_api_key: bool,
    /// Connected through a subscription sign-in instead of an API key.
    pub subscription: bool,
    /// Built into Anarlog (account or on-device), so it has no card to configure.
    pub built_in: bool,
}

pub const STT: &[ProviderInfo] = &[
    ProviderInfo {
        id: "anarlog",
        name: "Anarlog",
        badge: Some("Recommended"),
        base_url: "",
        needs_base_url: false,
        needs_api_key: false,
        subscription: false,
        built_in: true,
    },
    ProviderInfo {
        id: "soniqo",
        name: "Soniqo",
        badge: Some("On device"),
        base_url: "",
        needs_base_url: false,
        needs_api_key: false,
        subscription: false,
        built_in: true,
    },
    ProviderInfo {
        id: "apple_speech",
        name: "Apple Speech",
        badge: Some("On device"),
        base_url: "",
        needs_base_url: false,
        needs_api_key: false,
        subscription: false,
        built_in: true,
    },
    ProviderInfo {
        id: "local_file",
        name: "BYO-model",
        badge: Some("On device"),
        base_url: "",
        needs_base_url: false,
        needs_api_key: false,
        subscription: false,
        built_in: true,
    },
    ProviderInfo {
        id: "deepgram",
        name: "Deepgram",
        badge: None,
        base_url: "https://api.deepgram.com/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "assemblyai",
        name: "AssemblyAI",
        badge: None,
        base_url: "https://api.assemblyai.com",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "openai",
        name: "OpenAI",
        badge: None,
        base_url: "https://api.openai.com/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "openrouter",
        name: "OpenRouter",
        badge: Some("After recording"),
        base_url: "https://openrouter.ai/api/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "dashscope",
        name: "Alibaba Cloud Model Studio",
        badge: None,
        base_url: "https://dashscope-intl.aliyuncs.com",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "zai",
        name: "Z.AI",
        badge: Some("After recording"),
        base_url: "https://api.z.ai/api/paas/v4",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "siliconflow",
        name: "SiliconFlow",
        badge: Some("After recording"),
        base_url: "https://api.siliconflow.com/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "google_generative_ai",
        name: "Google Gemini",
        badge: None,
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "google_cloud",
        name: "Google Cloud Speech-to-Text",
        badge: Some("After recording"),
        base_url: "https://speech.googleapis.com/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "aws_transcribe",
        name: "Amazon Transcribe",
        badge: Some("Gateway"),
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "azure_speech",
        name: "Azure AI Speech",
        badge: Some("After recording"),
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "elevenlabs",
        name: "ElevenLabs",
        badge: None,
        base_url: "https://api.elevenlabs.io",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "soniox",
        name: "Soniox",
        badge: None,
        base_url: "https://api.soniox.com",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "meta",
        name: "Meta Muse",
        badge: None,
        base_url: "https://api.meta.ai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "speechmatics",
        name: "Speechmatics",
        badge: Some("After recording"),
        base_url: "https://eu1.asr.api.speechmatics.com/v2",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "groq",
        name: "Groq",
        badge: Some("After recording"),
        base_url: "https://api.groq.com/openai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "mistral",
        name: "Mistral",
        badge: None,
        base_url: "https://api.mistral.ai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "revai",
        name: "Rev AI",
        badge: Some("After recording"),
        base_url: "https://api.rev.ai/speechtotext/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "gladia",
        name: "Gladia",
        badge: None,
        base_url: "https://api.gladia.io",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "cartesia",
        name: "Cartesia",
        badge: None,
        base_url: "https://api.cartesia.ai",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "cloudflare_workers_ai",
        name: "Cloudflare Workers AI",
        badge: None,
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "together",
        name: "Together AI",
        badge: Some("After recording"),
        base_url: "https://api.together.xyz/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "xai",
        name: "xAI",
        badge: None,
        base_url: "https://api.x.ai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "smallestai",
        name: "Smallest AI",
        badge: None,
        base_url: "https://api.smallest.ai",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "wisprflow",
        name: "Wispr Flow",
        badge: None,
        base_url: "https://platform-api.wisprflow.ai",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "inworld",
        name: "Inworld",
        badge: None,
        base_url: "https://api.inworld.ai",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "gradium",
        name: "Gradium",
        badge: None,
        base_url: "https://api.gradium.ai",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "modulate",
        name: "Modulate",
        badge: None,
        base_url: "https://platform.modulate.ai",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "alebex",
        name: "Alebex",
        badge: None,
        base_url: "https://asr.alebex.ai",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "nvidia",
        name: "NVIDIA Speech NIM",
        badge: Some("Self-hosted"),
        base_url: "",
        needs_base_url: true,
        needs_api_key: false,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "amazon_bedrock",
        name: "Amazon Bedrock",
        badge: Some("Gateway"),
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "nari",
        name: "Nari Labs",
        badge: None,
        base_url: "https://api.narilabs.com",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "pyannote",
        name: "pyannoteAI",
        badge: Some("After recording"),
        base_url: "https://api.pyannote.ai",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "cohere",
        name: "Cohere",
        badge: Some("After recording"),
        base_url: "https://api.cohere.com/v2",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "aquavoice",
        name: "AquaVoice",
        badge: Some("After recording"),
        base_url: "https://api.aquavoice.com/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "custom",
        name: "Custom",
        badge: None,
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
];

pub const LLM: &[ProviderInfo] = &[
    ProviderInfo {
        id: "anarlog",
        name: "Anarlog",
        badge: Some("Recommended"),
        base_url: "",
        needs_base_url: false,
        needs_api_key: false,
        subscription: false,
        built_in: true,
    },
    ProviderInfo {
        id: "claude",
        name: "Claude",
        badge: Some("Subscription"),
        base_url: "https://api.anthropic.com/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: true,
        built_in: false,
    },
    ProviderInfo {
        id: "chatgpt",
        name: "ChatGPT",
        badge: Some("Subscription"),
        base_url: "https://chatgpt.com/backend-api/codex",
        needs_base_url: false,
        needs_api_key: true,
        subscription: true,
        built_in: false,
    },
    ProviderInfo {
        id: "grok",
        name: "Grok",
        badge: Some("Subscription"),
        base_url: "https://api.x.ai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: true,
        built_in: false,
    },
    ProviderInfo {
        id: "github_copilot",
        name: "GitHub Copilot",
        badge: Some("Subscription"),
        base_url: "https://api.githubcopilot.com",
        needs_base_url: false,
        needs_api_key: true,
        subscription: true,
        built_in: false,
    },
    ProviderInfo {
        id: "kimi_code",
        name: "Kimi Code",
        badge: Some("Subscription"),
        base_url: "https://api.kimi.com/coding/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: true,
        built_in: false,
    },
    ProviderInfo {
        id: "openai",
        name: "OpenAI",
        badge: None,
        base_url: "https://api.openai.com/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "anthropic",
        name: "Anthropic",
        badge: None,
        base_url: "https://api.anthropic.com/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "google_generative_ai",
        name: "Google Gemini",
        badge: None,
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "openrouter",
        name: "OpenRouter",
        badge: None,
        base_url: "https://openrouter.ai/api/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "venice",
        name: "Venice",
        badge: None,
        base_url: "https://api.venice.ai/api/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "moonshot",
        name: "Moonshot AI",
        badge: None,
        base_url: "https://api.moonshot.ai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "zai",
        name: "Z.AI",
        badge: None,
        base_url: "https://api.z.ai/api/paas/v4",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "deepseek",
        name: "DeepSeek",
        badge: None,
        base_url: "https://api.deepseek.com",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "alibaba_cloud",
        name: "Alibaba Cloud Model Studio",
        badge: None,
        base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "siliconflow",
        name: "SiliconFlow",
        badge: None,
        base_url: "https://api.siliconflow.com/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "amazon_bedrock",
        name: "Amazon Bedrock",
        badge: None,
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "azure_openai",
        name: "Azure OpenAI",
        badge: None,
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "google_vertex_ai",
        name: "Google Vertex AI",
        badge: None,
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "azure_ai",
        name: "Azure AI Foundry",
        badge: None,
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "groq",
        name: "Groq",
        badge: None,
        base_url: "https://api.groq.com/openai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "ollama",
        name: "Ollama",
        badge: None,
        base_url: "http://127.0.0.1:11434/v1",
        needs_base_url: false,
        needs_api_key: false,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "xai",
        name: "xAI",
        badge: None,
        base_url: "https://api.x.ai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "mistral",
        name: "Mistral",
        badge: None,
        base_url: "https://api.mistral.ai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "meta",
        name: "Meta Muse",
        badge: None,
        base_url: "https://api.meta.ai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "together",
        name: "Together AI",
        badge: None,
        base_url: "https://api.together.xyz/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "cohere",
        name: "Cohere",
        badge: None,
        base_url: "https://api.cohere.ai/compatibility/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "fireworks",
        name: "Fireworks AI",
        badge: None,
        base_url: "https://api.fireworks.ai/inference/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "cloudflare_workers_ai",
        name: "Cloudflare Workers AI",
        badge: None,
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "cerebras",
        name: "Cerebras",
        badge: None,
        base_url: "https://api.cerebras.ai/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "lmstudio",
        name: "LM Studio",
        badge: None,
        base_url: "http://127.0.0.1:1234/v1",
        needs_base_url: false,
        needs_api_key: false,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "unsloth",
        name: "Unsloth",
        badge: None,
        base_url: "http://127.0.0.1:8888/v1",
        needs_base_url: false,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
    ProviderInfo {
        id: "apple_foundation",
        name: "Apple Intelligence",
        badge: None,
        base_url: "",
        needs_base_url: false,
        needs_api_key: false,
        subscription: false,
        built_in: true,
    },
    ProviderInfo {
        id: "custom",
        name: "Custom",
        badge: None,
        base_url: "",
        needs_base_url: true,
        needs_api_key: true,
        subscription: false,
        built_in: false,
    },
];

pub const APPLE_FOUNDATION_MODEL: &str = "System Language Model";

/// `models` of each transcription provider in `settings/ai/stt/shared.tsx`; custom and
/// NVIDIA take a typed model identifier instead.
pub fn stt_models(provider: &str) -> &'static [&'static str] {
    match provider {
        "anarlog" => &["cloud"],
        "soniqo" => &["soniqo-parakeet-streaming", "soniqo-parakeet-batch"],
        "apple_speech" => &["apple-speech"],
        "deepgram" => &[
            "flux-general-multi",
            "flux-general-en",
            "nova-3-general",
            "nova-3-medical",
        ],
        "assemblyai" => &["universal-3-5-pro", "universal-3-5-pro-realtime"],
        "openai" => &[
            "gpt-live-transcribe",
            "gpt-transcribe",
            "gpt-4o-transcribe-diarize",
            "whisper-1",
        ],
        "openrouter" => &[
            "openai/gpt-transcribe",
            "mistralai/voxtral-mini-transcribe",
            "openai/whisper-large-v3-turbo",
            "openai/whisper-large-v3",
            "fish-audio/transcribe-1",
            "x-ai/grok-stt-1.0",
            "deepgram/nova-3",
            "microsoft/mai-transcribe-2",
            "microsoft/mai-transcribe-1.5",
            "nvidia/parakeet-tdt-0.6b-v3",
            "qwen/qwen3-asr-flash-2026-02-10",
            "qwen/qwen3-asr-1.7b",
            "qwen/qwen3-asr-0.6b",
            "nvidia/nemotron-3.5-asr-streaming-multilingual-0.6b",
            "mistralai/voxtral-small-24b-2507-stt",
            "mistralai/voxtral-mini-3b-2507",
            "google/chirp-3",
            "openai/whisper-1",
        ],
        "dashscope" => &[
            "qwen-audio-3.1-asr-flash-streaming",
            "qwen3-asr-flash-realtime",
            "qwen3-asr-flash-realtime-2026-02-10",
        ],
        "zai" => &["glm-asr-2512"],
        "siliconflow" => &["FunAudioLLM/SenseVoiceSmall", "TeleAI/TeleSpeechASR"],
        "groq" => &["whisper-large-v3-turbo", "whisper-large-v3"],
        "xai" => &["xai-stt"],
        "inworld" => &["inworld/inworld-stt-1"],
        "gradium" => &["default"],
        "modulate" => &[
            "velma-2-stt-streaming-multilingual-vfast",
            "velma-2-stt-streaming-english-v2",
        ],
        "alebex" => &["alebex-asr"],
        "amazon_bedrock" => &["amazon.nova-2-sonic-v1:0"],
        "nari" => &["qwen3-asr-fast", "qwen3-asr"],
        "wisprflow" => &["flow"],
        "smallestai" => &["pulse", "pulse-pro"],
        "together" => &[
            "openai/whisper-large-v3",
            "nvidia/parakeet-tdt-0.6b-v3",
            "nvidia/nemotron-3.5-asr-streaming-0.6b",
            "nvidia/nemotron-3-asr-streaming-0.6b",
        ],
        "speechmatics" => &["enhanced", "standard"],
        "azure_speech" => &["fast-transcription"],
        "google_cloud" => &["latest_long"],
        "google_generative_ai" => &["gemini-3.5-transcribe-live", "gemini-3.5-transcribe"],
        "aws_transcribe" => &["amazon-transcribe"],
        "revai" => &["machine"],
        "cartesia" => &["ink-2"],
        "cloudflare_workers_ai" => &["nova-3"],
        "gladia" => &["solaria-3", "solaria-1"],
        "soniox" => &["stt-rt-v5"],
        "meta" => &["muse-voice-transcribe-1.0"],
        "elevenlabs" => &["scribe_v2", "scribe_v2_realtime"],
        "mistral" => &["voxtral-mini-2602", "voxtral-mini-transcribe-realtime-2602"],
        "pyannote" => &["parakeet-tdt-0.6b-v3", "faster-whisper-large-v3-turbo"],
        "aquavoice" => &["avalon-v1.5"],
        "cohere" => &[
            "cohere-transcribe-03-2026",
            "cohere-transcribe-arabic-07-2026",
        ],
        _ => &[],
    }
}

/// `displayModelId` (`settings/ai/stt/shared.tsx`): how the model menu names a model.
pub fn stt_model_label(model: &str) -> &str {
    match model {
        "qwen3-asr-fast" => "Qwen3 ASR Fast",
        "qwen3-asr" => "Qwen3 ASR",
        "cloud" => "Pro (Cloud)",
        "local-file" => "whisper.cpp .bin",
        "nova-3" | "nova-3-general" => "Nova 3",
        "nova-3-medical" => "Nova 3 Medical",
        "flux-general-multi" => "Flux General Multilingual",
        "flux-general-en" => "Flux General English",
        "universal-3-5-pro-realtime" => "Universal 3.5 Pro Realtime",
        "universal-3-5-pro" => "Universal 3.5 Pro",
        "u3-rt-pro" => "Universal 3 Pro Realtime",
        "universal-3-pro" | "universal" => "Universal 3 Pro",
        "stt-v5" | "stt-rt-v5" | "stt-async-v5" => "Soniox 5",
        "muse-voice-transcribe-1.0" => "Muse Voice Transcribe",
        "stt-v4" | "stt-rt-v4" | "stt-async-v4" => "Soniox 4",
        "stt-v3" | "stt-rt-v3" | "stt-async-v3" => "Soniox 3",
        "solaria-1" => "Solaria 1",
        "solaria-3" => "Solaria 3",
        "scribe_v2_realtime" => "Scribe V2 Realtime",
        "scribe_v2" => "Scribe V2",
        "whisper-1" => "Whisper 1",
        "gpt-live-transcribe" => "GPT Live Transcribe",
        "gpt-transcribe" => "GPT Transcribe",
        "ink-whisper" => "Ink Whisper",
        "ink-2" => "Ink 2",
        "gpt-4o-transcribe" => "GPT-4o Transcribe",
        "gpt-4o-transcribe-diarize" => "GPT-4o Transcribe Diarize",
        "gpt-4o-mini-transcribe" => "GPT-4o mini Transcribe",
        "voxtral-mini-transcribe-realtime-2602" => "Voxtral Realtime",
        "qwen-audio-3.1-asr-flash-streaming" => "Qwen-Audio 3.1 ASR Flash Streaming",
        "qwen3-asr-flash-realtime" => "Qwen3 ASR Flash Realtime",
        "qwen3-asr-flash-realtime-2026-02-10" => "Qwen3 ASR Flash Realtime (2026-02-10)",
        "glm-asr-2512" => "GLM ASR",
        "FunAudioLLM/SenseVoiceSmall" => "SenseVoice Small",
        "TeleAI/TeleSpeechASR" => "TeleSpeech ASR",
        "voxtral-mini-2602" => "Voxtral Mini Transcribe 2",
        "avalon-v1.5" => "Avalon 1.5",
        "avalon-v1-en" => "Avalon V1",
        "cohere-transcribe-03-2026" => "Cohere Transcribe",
        "cohere-transcribe-arabic-07-2026" => "Cohere Transcribe Arabic",
        "whisper-large-v3-turbo" => "Whisper Large V3 Turbo",
        "whisper-v3-turbo" => "Whisper V3 Turbo",
        "whisper-large-v3" => "Whisper Large V3",
        "openai/whisper-large-v3" => "Whisper Large V3",
        "xai-stt" => "xAI Speech to Text",
        "pulse" => "Pulse",
        "pulse-pro" => "Pulse Pro",
        "gemini-3.5-transcribe-live" | "gemini-3.5-transcribe-live-preview" => {
            "3.5 Transcribe Live"
        }
        "gemini-3.5-transcribe" | "gemini-3.5-transcribe-preview" => "3.5 Transcribe",
        "enhanced" => "Enhanced",
        "standard" => "Standard",
        "fast-transcription" => "Fast Transcription",
        "latest_long" => "Latest Long",
        "amazon-transcribe" => "Amazon Transcribe",
        "machine" => "Machine Transcription",
        "apple-speech" => "Apple Speech",
        "soniqo-parakeet-streaming" => "Parakeet Streaming",
        "soniqo-parakeet-batch" => "Parakeet Batch",
        "soniqo-omnilingual" => "Omnilingual ASR",
        "soniqo-qwen3-small" => "Qwen3 ASR 0.6B",
        "soniqo-qwen3-large" => "Qwen3 ASR 1.7B",
        "parakeet-tdt-0.6b-v3" => "Parakeet TDT 0.6B V3",
        "faster-whisper-large-v3-turbo" => "Faster Whisper Large V3 Turbo",
        "fish-audio/transcribe-1" => "Transcribe 1",
        "x-ai/grok-stt-1.0" => "Grok STT 1.0",
        "deepgram/nova-3" => "Nova 3",
        "microsoft/mai-transcribe-2" => "MAI Transcribe 2",
        "microsoft/mai-transcribe-1.5" => "MAI Transcribe 1.5",
        "nvidia/parakeet-tdt-0.6b-v3" => "Parakeet TDT 0.6B V3",
        "nvidia/nemotron-3-asr-streaming-0.6b" => "Nemotron 3 ASR 0.6B",
        "nvidia/nemotron-3.5-asr-streaming-0.6b" => "Nemotron 3.5 ASR 0.6B",
        "nvidia/nemotron-3.5-asr-streaming-multilingual-0.6b" => {
            "Nemotron 3.5 ASR Multilingual 0.6B"
        }
        "mistralai/voxtral-mini-transcribe" => "Voxtral Mini Transcribe",
        "mistralai/voxtral-mini-3b-2507" => "Voxtral Mini 3B",
        "mistralai/voxtral-small-24b-2507-stt" => "Voxtral Small 24B",
        "qwen/qwen3-asr-flash-2026-02-10" => "Qwen3 ASR Flash",
        "qwen/qwen3-asr-0.6b" => "Qwen3 ASR 0.6B",
        "qwen/qwen3-asr-1.7b" => "Qwen3 ASR 1.7B",
        "google/chirp-3" => "Chirp 3",
        _ => model.strip_prefix("openai/").map_or(model, stt_model_label),
    }
}

/// `getDefaultSttModel` (`stt/model-selection.ts`): the model a provider without a model list
/// starts with.
pub fn default_stt_model(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "soniqo" => "soniqo-parakeet-streaming",
        "apple_speech" => "apple-speech",
        "local_file" => "local-file",
        "deepgram" => "nova-3-general",
        "assemblyai" => "universal-3-5-pro",
        "openai" => "gpt-live-transcribe",
        "openrouter" => "openai/gpt-transcribe",
        "cartesia" => "ink-2",
        "cloudflare_workers_ai" => "nova-3",
        "gladia" => "solaria-1",
        "soniox" => "stt-rt-v5",
        "elevenlabs" => "scribe_v2",
        "mistral" => "voxtral-mini-2602",
        "meta" => "muse-voice-transcribe-1.0",
        "pyannote" => "parakeet-tdt-0.6b-v3",
        "wisprflow" => "flow",
        "aquavoice" => "avalon-v1.5",
        "cohere" => "cohere-transcribe-03-2026",
        "dashscope" => "qwen3-asr-flash-realtime",
        "zai" => "glm-asr-2512",
        "siliconflow" => "FunAudioLLM/SenseVoiceSmall",
        "fireworks" => "whisper-v3-turbo",
        "groq" => "whisper-large-v3-turbo",
        "xai" => "xai-stt",
        "smallestai" => "pulse",
        "inworld" => "inworld/inworld-stt-1",
        "gradium" => "default",
        "modulate" => "velma-2-stt-streaming-multilingual-vfast",
        "alebex" => "alebex-asr",
        "nvidia" => "nemotron-asr-streaming",
        "amazon_bedrock" => "amazon.nova-2-sonic-v1:0",
        "nari" => "qwen3-asr-fast",
        "together" => "openai/whisper-large-v3",
        "speechmatics" => "enhanced",
        "azure_speech" => "fast-transcription",
        "google_cloud" => "latest_long",
        "google_generative_ai" => "gemini-3.5-transcribe-live",
        "aws_transcribe" => "amazon-transcribe",
        "revai" => "machine",
        _ => return None,
    })
}

/// `ANARLOG_PRO_LLM_MODELS` (`settings/ai/shared/anarlog-pro-models.ts`): the hosted
/// language models and their labels, "Auto" first.
pub const ANARLOG_LLM_MODELS: &[(&str, &str)] = &[
    ("Auto", "Pro (Cloud)"),
    ("~anthropic/claude-sonnet-latest", "Claude Sonnet"),
    ("~anthropic/claude-opus-latest", "Claude Opus"),
    ("~anthropic/claude-haiku-latest", "Claude Haiku"),
    ("~openai/gpt-sol-latest", "GPT Sol"),
    ("~openai/gpt-astra-latest", "GPT Astra"),
    ("~openai/gpt-terra-latest", "GPT Terra"),
    ("~openai/gpt-luna-latest", "GPT Luna"),
    ("~google/gemini-pro-latest", "Gemini Pro"),
    ("~google/gemini-flash-latest", "Gemini Flash"),
    ("~x-ai/grok-latest", "Grok"),
    ("~moonshotai/kimi-latest", "Kimi"),
    ("~deepseek/deepseek-pro-latest", "DeepSeek Pro"),
    ("~deepseek/deepseek-flash-latest", "DeepSeek Flash"),
    ("~z-ai/glm-latest", "GLM"),
    ("~z-ai/glm-flash-latest", "GLM Flash"),
];

/// A transcription provider's `description`, shown under its name in the provider menu.
pub fn stt_description(provider: &str) -> Option<&'static str> {
    (provider == "custom").then_some("Deepgram-compatible")
}

/// Unlocked fork: how quickly a transcription model returns text relative to its accuracy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Fast,
    Balanced,
    Accurate,
}

impl Speed {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Balanced => "Balanced",
            Self::Accurate => "Accurate",
        }
    }
}

/// Unlocked fork: what using a transcription provider costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pricing {
    /// Runs on this Mac with no account.
    Free,
    /// Billed by the provider to the API key entered here.
    ApiKey,
    /// Included with an Anarlog Pro plan.
    AnarlogPro,
}

impl Pricing {
    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::ApiKey => "Paid (API key)",
            Self::AnarlogPro => "Anarlog Pro",
        }
    }
}

/// Unlocked fork: the facts behind a transcription provider's badges in "Add model". Every
/// field is optional where the answer is not certain: a missing badge is better than a wrong
/// one. `custom_vocabulary` mirrors whether the provider's adapter in
/// `crates/owhisper-client/src/adapter` sends `params.keywords` (the Dictionary), or for the
/// in-process engines whether they take any hint at all.
#[derive(Clone, Copy, Debug)]
pub struct SttMeta {
    pub provider: &'static str,
    /// Runs on this Mac.
    pub local: bool,
    pub open_source: Option<bool>,
    pub pricing: Option<Pricing>,
    pub speed: Option<Speed>,
    pub languages_note: Option<&'static str>,
    pub custom_vocabulary: Option<bool>,
    pub runs_where: Option<&'static str>,
}

const fn cloud(provider: &'static str) -> SttMeta {
    SttMeta {
        provider,
        local: false,
        open_source: None,
        pricing: Some(Pricing::ApiKey),
        speed: None,
        languages_note: None,
        custom_vocabulary: None,
        runs_where: Some("Provider cloud"),
    }
}

const fn on_device(provider: &'static str) -> SttMeta {
    SttMeta {
        provider,
        local: true,
        open_source: None,
        pricing: Some(Pricing::Free),
        speed: None,
        languages_note: None,
        custom_vocabulary: None,
        runs_where: Some("On this Mac"),
    }
}

/// One row per [`STT`] provider.
pub const STT_META: &[SttMeta] = &[
    SttMeta {
        pricing: Some(Pricing::AnarlogPro),
        custom_vocabulary: Some(true),
        runs_where: Some("Anarlog cloud"),
        ..cloud("anarlog")
    },
    SttMeta {
        // NVIDIA Parakeet, whose weights are openly licensed.
        open_source: Some(true),
        custom_vocabulary: Some(false),
        ..on_device("soniqo")
    },
    SttMeta {
        open_source: Some(false),
        speed: Some(Speed::Fast),
        languages_note: Some("Languages installed in macOS"),
        custom_vocabulary: Some(false),
        ..on_device("apple_speech")
    },
    SttMeta {
        // whisper.cpp with a Whisper .bin you supply.
        open_source: Some(true),
        languages_note: Some("Depends on the .bin model"),
        custom_vocabulary: Some(true),
        ..on_device("local_file")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(true),
        ..cloud("deepgram")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(true),
        ..cloud("assemblyai")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(true),
        ..cloud("openai")
    },
    // Only `openai/gpt-transcribe` forwards keywords; see `stt_model_meta`.
    cloud("openrouter"),
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("dashscope")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("zai")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("siliconflow")
    },
    // Keywords reach the live adapter only; see `stt_model_meta`.
    SttMeta {
        open_source: Some(false),
        ..cloud("google_generative_ai")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(true),
        ..cloud("google_cloud")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(false),
        runs_where: Some("Your AWS gateway"),
        ..cloud("aws_transcribe")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(false),
        runs_where: Some("Your Azure region"),
        ..cloud("azure_speech")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(false),
        ..cloud("elevenlabs")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(true),
        ..cloud("soniox")
    },
    SttMeta {
        custom_vocabulary: Some(true),
        ..cloud("meta")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(true),
        // The catalog's default endpoint is `eu1`.
        runs_where: Some("EU (default endpoint)"),
        ..cloud("speechmatics")
    },
    SttMeta {
        speed: Some(Speed::Fast),
        custom_vocabulary: Some(false),
        ..cloud("groq")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("mistral")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(true),
        ..cloud("revai")
    },
    SttMeta {
        open_source: Some(false),
        custom_vocabulary: Some(true),
        ..cloud("gladia")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("cartesia")
    },
    SttMeta {
        runs_where: Some("Your Cloudflare account"),
        ..cloud("cloudflare_workers_ai")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("together")
    },
    SttMeta {
        custom_vocabulary: Some(true),
        ..cloud("xai")
    },
    // Keywords reach the live adapter only.
    cloud("smallestai"),
    SttMeta {
        custom_vocabulary: Some(true),
        ..cloud("wisprflow")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("inworld")
    },
    SttMeta {
        custom_vocabulary: Some(true),
        ..cloud("gradium")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("modulate")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("alebex")
    },
    SttMeta {
        pricing: None,
        custom_vocabulary: Some(true),
        runs_where: Some("Self-hosted"),
        ..cloud("nvidia")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        runs_where: Some("Your AWS account"),
        ..cloud("amazon_bedrock")
    },
    SttMeta {
        custom_vocabulary: Some(true),
        ..cloud("nari")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("pyannote")
    },
    SttMeta {
        custom_vocabulary: Some(false),
        ..cloud("cohere")
    },
    SttMeta {
        custom_vocabulary: Some(true),
        ..cloud("aquavoice")
    },
    SttMeta {
        pricing: None,
        runs_where: Some("Your server"),
        ..cloud("custom")
    },
];

pub fn stt_meta(provider: &str) -> Option<&'static SttMeta> {
    STT_META.iter().find(|meta| meta.provider == provider)
}

/// Unlocked fork: a provider's [`SttMeta`] refined for one of its models: open weights,
/// speed and keyword support that differ per model, and Portuguese support as the adapters
/// in `owhisper-client` report it.
#[derive(Clone, Copy, Debug)]
pub struct SttModelMeta {
    pub meta: SttMeta,
    pub portuguese: Option<bool>,
}

pub fn stt_model_meta(provider: &str, model: &str) -> Option<SttModelMeta> {
    let mut meta = *stt_meta(provider)?;
    let lower = model.to_ascii_lowercase();
    // Openly licensed model families, whoever hosts them.
    if ["whisper", "parakeet", "sensevoice", "nemotron"]
        .iter()
        .any(|family| lower.contains(family))
        || matches!(
            model,
            "mistralai/voxtral-mini-3b-2507" | "mistralai/voxtral-small-24b-2507-stt"
        )
    {
        meta.open_source = Some(true);
    }
    if let Some(speed) = model_speed(model) {
        meta.speed = Some(speed);
    }
    match (provider, model) {
        ("openrouter", "openai/gpt-transcribe") => meta.custom_vocabulary = Some(true),
        ("google_generative_ai", model) if model.contains("-live") => {
            meta.custom_vocabulary = Some(true)
        }
        ("soniqo", "soniqo-parakeet-streaming") => meta.languages_note = Some("English only"),
        ("soniqo", "soniqo-parakeet-batch") => meta.languages_note = Some("25 European languages"),
        _ => {}
    }
    Some(SttModelMeta {
        meta,
        portuguese: stt_portuguese(provider, model),
    })
}

fn model_speed(model: &str) -> Option<Speed> {
    Some(match model {
        "soniqo-parakeet-batch" => Speed::Balanced,
        "whisper-large-v3" | "openai/whisper-large-v3" => Speed::Accurate,
        "whisper-large-v3-turbo" | "faster-whisper-large-v3-turbo" => Speed::Fast,
        "nova-3" | "nova-3-general" | "nova-3-medical" | "deepgram/nova-3" => Speed::Fast,
        "universal-3-5-pro" | "gpt-transcribe" | "scribe_v2" | "enhanced" => Speed::Accurate,
        "standard" => Speed::Fast,
        model
            if ["realtime", "streaming", "-live", "stt-rt-", "flux-"]
                .iter()
                .any(|marker| model.contains(marker)) =>
        {
            Speed::Fast
        }
        _ => return None,
    })
}

/// Whether `model` transcribes Portuguese live or after recording. On-device engines answer
/// from their model cards; the rest from their adapter's language tables. `None` is unknown.
pub fn stt_portuguese(provider: &str, model: &str) -> Option<bool> {
    match (provider, model) {
        // Soniqo's Parakeet streaming model is English-only; its batch model (Parakeet TDT
        // v3) covers 25 European languages, Portuguese among them.
        ("soniqo", "soniqo-parakeet-streaming") => return Some(false),
        ("soniqo", "soniqo-parakeet-batch") => return Some(true),
        ("soniqo" | "apple_speech" | "local_file" | "custom" | "cloudflare_workers_ai", _) => {
            return None;
        }
        _ => {}
    }
    let adapter: owhisper_client::AdapterKind = provider.parse().ok()?;
    let languages = ["pt".parse::<anlg_language::Language>().ok()?];
    let model = (!model.is_empty()).then_some(model);
    let supported = adapter.is_supported_languages_live(&languages, model)
        || adapter.is_supported_languages_batch(&languages, model);
    // A table without Portuguese may just be incomplete, so only a yes is reported.
    supported.then_some(true)
}

/// The badges "Your models" and "Add model" show for `model`, most important first.
pub fn stt_badges(provider: &str, model: &str) -> Vec<&'static str> {
    let Some(SttModelMeta { meta, portuguese }) = stt_model_meta(provider, model) else {
        return Vec::new();
    };
    let mut badges = vec![if meta.local { "Local" } else { "Cloud" }];
    badges.extend(meta.pricing.map(Pricing::label));
    badges.extend(
        meta.open_source
            .map(|open| if open { "Open source" } else { "Proprietary" }),
    );
    badges.extend(meta.speed.map(Speed::label));
    if portuguese == Some(true) {
        badges.push("Portuguese");
    }
    badges.extend(meta.languages_note);
    badges.extend(meta.custom_vocabulary.map(|vocabulary| {
        if vocabulary {
            "Custom vocabulary"
        } else {
            "No custom vocabulary"
        }
    }));
    badges.extend(meta.runs_where);
    badges.dedup();
    badges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_transcription_provider_and_model_has_badge_metadata() {
        for info in STT {
            let meta =
                stt_meta(info.id).unwrap_or_else(|| panic!("{} has no row in STT_META", info.id));
            assert_eq!(
                meta.local,
                info.built_in && info.id != "anarlog",
                "{}",
                info.id
            );
            for model in stt_models(info.id)
                .iter()
                .copied()
                .chain(default_stt_model(info.id))
            {
                assert!(
                    stt_model_meta(info.id, model).is_some(),
                    "{}/{model} has no metadata",
                    info.id
                );
                assert!(!stt_badges(info.id, model).is_empty());
            }
        }
        for meta in STT_META {
            assert_eq!(
                STT_META
                    .iter()
                    .filter(|other| other.provider == meta.provider)
                    .count(),
                1,
                "{} is listed twice",
                meta.provider
            );
            assert!(
                STT.iter().any(|info| info.id == meta.provider),
                "{} is not in the catalog",
                meta.provider
            );
        }
    }

    #[test]
    fn custom_vocabulary_follows_the_adapters_that_send_keywords() {
        for provider in [
            "deepgram",
            "soniox",
            "assemblyai",
            "gladia",
            "speechmatics",
            "openai",
            "local_file",
        ] {
            assert_eq!(
                stt_meta(provider).unwrap().custom_vocabulary,
                Some(true),
                "{provider}"
            );
        }
        for provider in ["soniqo", "apple_speech"] {
            assert_eq!(
                stt_meta(provider).unwrap().custom_vocabulary,
                Some(false),
                "{provider}"
            );
            assert!(stt_badges(provider, "").contains(&"No custom vocabulary"));
        }
        assert_eq!(
            stt_model_meta("openrouter", "openai/gpt-transcribe")
                .unwrap()
                .meta
                .custom_vocabulary,
            Some(true)
        );
        assert_eq!(
            stt_model_meta("openrouter", "google/chirp-3")
                .unwrap()
                .meta
                .custom_vocabulary,
            None
        );
    }

    #[test]
    fn badges_tell_local_free_models_from_paid_cloud_ones() {
        let soniqo = stt_badges("soniqo", "soniqo-parakeet-batch");
        for badge in ["Local", "Free", "Open source", "Portuguese", "On this Mac"] {
            assert!(soniqo.contains(&badge), "{soniqo:?}");
        }
        assert!(stt_badges("soniqo", "soniqo-parakeet-streaming").contains(&"English only"));
        assert!(!stt_badges("soniqo", "soniqo-parakeet-streaming").contains(&"Portuguese"));
        let deepgram = stt_badges("deepgram", "nova-3-general");
        for badge in [
            "Cloud",
            "Paid (API key)",
            "Proprietary",
            "Fast",
            "Custom vocabulary",
        ] {
            assert!(deepgram.contains(&badge), "{deepgram:?}");
        }
        assert!(stt_badges("anarlog", "cloud").contains(&"Anarlog Pro"));
        assert!(stt_badges("groq", "whisper-large-v3").contains(&"Open source"));
        assert!(stt_badges("groq", "whisper-large-v3").contains(&"Accurate"));
    }
}
