//! The llama.cpp backend.
//!
//! The model loads once and stays in memory. Each job gets a fresh context,
//! which means a fresh KV cache: no state from one translation survives into
//! the next, and the cache that held the previous text is freed when the job
//! ends. Creating a context costs a few tens of milliseconds, which `Stats`
//! reports as `context_ms` so the cost stays visible.
//!
//! Decoding is greedy. Phase 0 wants reproducible output more than it wants
//! the last bit of quality, and the evaluation in Phase 1 needs the same
//! answer for the same input on every run.

use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use dolm_core::SecretText;
use dolm_models::prompt::FormatSpec;
use dolm_models::verify::sha256_hex;
use dolm_models::{Family, Part};
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use llama_cpp_2::{LlamaBackendDeviceType, LogOptions, list_llama_ggml_backend_devices};

use crate::{Engine, EngineError, Finish, Request, Stats, Translation, Utf8Stream};

/// How to load and run a model.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Layers to put on the GPU. `None` means all of them. Without the `cuda`
    /// feature this has no effect and everything runs on the CPU.
    pub gpu_layers: Option<u32>,
    /// Context size in tokens: prompt plus answer.
    pub context_tokens: u32,
    /// CPU threads. `None` picks half the logical cores, which on a
    /// hyper-threaded CPU is the number of physical ones.
    pub threads: Option<i32>,
    /// Pass llama.cpp's own log output on to `tracing`. Off by default, since
    /// it's noisy and dolm reports what matters itself.
    pub llama_logs: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            gpu_layers: None,
            context_tokens: 4096,
            threads: None,
            llama_logs: false,
        }
    }
}

/// What loading the model cost.
#[derive(Clone, Debug)]
pub struct LoadInfo {
    pub load_ms: f64,
    /// Name of the GPU, if llama.cpp found one.
    pub gpu: Option<String>,
    /// Drop in free GPU memory across the load. Other programs allocate and
    /// free memory too, so treat this as an estimate, not an exact figure.
    pub vram_bytes: Option<u64>,
    /// Free GPU memory just before the load. Comparing later readings of
    /// [`gpu_free_bytes`] against it gives the memory dolm holds at that point,
    /// KV cache included.
    pub vram_free_before: Option<u64>,
    /// Layers on the GPU, out of `layers`.
    pub gpu_layers: u32,
    pub layers: u32,
}

pub struct LlamaEngine {
    model: LlamaModel,
    family: Family,
    config: EngineConfig,
    stop_tokens: Vec<LlamaToken>,
    load: LoadInfo,
    name: String,
}

impl std::fmt::Debug for LlamaEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlamaEngine")
            .field("family", &self.family)
            .field("config", &self.config)
            .field("load", &self.load)
            .finish_non_exhaustive()
    }
}

static LOGS: Once = Once::new();
static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();

/// llama.cpp's backend can only be initialised once per process, so it lives
/// in a static. The first call also decides where llama.cpp's logs go.
fn backend(llama_logs: bool) -> Result<&'static LlamaBackend, EngineError> {
    LOGS.call_once(|| {
        llama_cpp_2::send_logs_to_tracing(LogOptions::default().with_logs_enabled(llama_logs));
    });
    BACKEND
        .get_or_init(|| LlamaBackend::init().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| EngineError::Load(e.clone()))
}

/// The llama.cpp release that `llama-cpp-2` 0.1.161 bundles. Recorded with
/// every benchmark run, since speed and output can change between releases.
/// Update it together with the crate.
pub const LLAMA_CPP_BUILD: &str = "b11429";

/// Free memory on the first GPU right now, or `None` without one. Cheap
/// enough to call once per job, not once per token.
pub fn gpu_free_bytes() -> Option<u64> {
    gpu_memory().map(|(_, free)| free)
}

/// The first GPU llama.cpp knows about, with its free memory.
fn gpu_memory() -> Option<(String, u64)> {
    list_llama_ggml_backend_devices()
        .into_iter()
        .find(|d| {
            matches!(
                d.device_type,
                LlamaBackendDeviceType::Gpu | LlamaBackendDeviceType::IntegratedGpu
            )
        })
        .map(|d| (d.description, d.memory_free as u64))
}

impl LlamaEngine {
    /// Load a model. The caller is responsible for having verified the file
    /// against the manifest first; this function trusts the path.
    pub fn load(path: &Path, family: Family, config: EngineConfig) -> Result<Self, EngineError> {
        let backend = backend(config.llama_logs)?;
        let before = gpu_memory();

        let params =
            LlamaModelParams::default().with_n_gpu_layers(config.gpu_layers.unwrap_or(u32::MAX));
        let start = Instant::now();
        let model = LlamaModel::load_from_file(backend, path, &params)
            .map_err(|e| EngineError::Load(format!("{}: {e}", path.display())))?;
        let load_ms = ms(start.elapsed());

        let after = gpu_memory();
        let layers = model.n_layer();
        let offload = backend.supports_gpu_offload() && before.is_some();
        let load = LoadInfo {
            load_ms,
            gpu: before.as_ref().map(|(name, _)| name.clone()),
            vram_bytes: match (&before, after) {
                (Some((_, b)), Some((_, a))) if offload => Some(b.saturating_sub(a)),
                _ => None,
            },
            vram_free_before: before.as_ref().map(|(_, free)| *free),
            gpu_layers: if offload {
                config.gpu_layers.unwrap_or(u32::MAX).min(layers)
            } else {
                0
            },
            layers,
        };

        let spec = family.spec();
        let stop_tokens = spec
            .stop
            .iter()
            .map(|&stop| single_token(&model, stop).ok_or(EngineError::StopToken(stop)))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            name: format!(
                "{} ({}, {}/{} layers on GPU)",
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                family.name(),
                load.gpu_layers,
                load.layers,
            ),
            model,
            family,
            config,
            stop_tokens,
            load,
        })
    }

    pub fn load_info(&self) -> &LoadInfo {
        &self.load
    }

    /// Tokenize a prompt part by part. Control parts must each be exactly one
    /// special token; text parts never produce special tokens.
    pub fn tokenize(&self, parts: &[Part]) -> Result<Vec<LlamaToken>, EngineError> {
        let vocab = self.model.vocab();
        let mut tokens = Vec::new();
        for part in parts {
            match part {
                Part::Control(token) => {
                    tokens.push(
                        single_token(&self.model, token).ok_or(EngineError::ControlToken(token))?,
                    );
                }
                Part::Text(text) => tokens.extend(vocab.tokenize(text.as_bytes(), false, false)),
            }
        }
        Ok(tokens)
    }

    /// Tokenize a whole string with special tokens parsed, the way a naive
    /// implementation would. Only the tests use this, to compare against
    /// [`Self::tokenize`].
    #[doc(hidden)]
    pub fn tokenize_joined(&self, text: &str) -> Vec<LlamaToken> {
        self.model.vocab().tokenize(text.as_bytes(), false, true)
    }

    fn threads(&self) -> i32 {
        self.config.threads.unwrap_or_else(|| {
            let logical = std::thread::available_parallelism().map_or(2, |n| n.get());
            i32::try_from((logical / 2).max(1)).unwrap_or(1)
        })
    }

    fn prompt(&self, request: &Request<'_>) -> Result<Vec<LlamaToken>, EngineError> {
        let prompt =
            self.family
                .prompt_with(request.pair, request.text, request.context, request.terms)?;
        self.tokenize(prompt.parts())
    }

    fn is_stop(&self, spec: &FormatSpec, token: LlamaToken) -> bool {
        self.stop_tokens.contains(&token)
            || (spec.trust_model_eog && self.model.vocab().is_eog(token))
    }
}

/// The one token `text` stands for, if it is a single special token.
fn single_token(model: &LlamaModel, text: &str) -> Option<LlamaToken> {
    match model
        .vocab()
        .tokenize(text.as_bytes(), false, true)
        .as_slice()
    {
        &[token] => Some(token),
        _ => None,
    }
}

impl Engine for LlamaEngine {
    fn name(&self) -> &str {
        &self.name
    }

    fn translate(
        &mut self,
        request: &Request<'_>,
        sink: &mut dyn FnMut(&str),
    ) -> Result<Translation, EngineError> {
        let start = Instant::now();
        let spec = self.family.spec();
        let tokens = self.prompt(request)?;
        if tokens.len() > spec.context_tokens as usize {
            return Err(EngineError::TooLong {
                tokens: tokens.len(),
                limit: spec.context_tokens,
            });
        }
        let n_ctx = self.config.context_tokens.max(tokens.len() as u32 + 1);
        let prompt_len = i32::try_from(tokens.len()).expect("checked against the context budget");

        let backend = backend(self.config.llama_logs)?;
        let params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(n_ctx))
            .with_n_batch(n_ctx)
            .with_n_threads(self.threads())
            .with_n_threads_batch(self.threads());
        let mut ctx = self
            .model
            .new_context(backend, params)
            .map_err(|e| EngineError::Inference(format!("can't create a context: {e}")))?;
        let context_ms = ms(start.elapsed());

        let mut batch = LlamaBatch::new(n_ctx as usize, 1);
        let last = tokens.len() - 1;
        for (i, &token) in tokens.iter().enumerate() {
            batch
                .add(token, i as i32, &[0], i == last)
                .map_err(|e| EngineError::Inference(e.to_string()))?;
        }
        let prompt_start = Instant::now();
        ctx.decode(&mut batch)
            .map_err(|e| EngineError::Inference(e.to_string()))?;
        let prompt_ms = ms(prompt_start.elapsed());

        let vocab = self.model.vocab();
        let mut sampler = LlamaSampler::greedy();
        let mut utf8 = Utf8Stream::new();
        let mut text = SecretText::default();
        let mut piece = String::new();
        let mut finish = Finish::Length;
        let mut generated = 0u32;
        let mut first_token_ms = None;
        let mut position = prompt_len;
        let generate_start = Instant::now();

        loop {
            if request.cancel.is_cancelled() {
                finish = Finish::Cancelled;
                break;
            }
            if generated >= request.max_new_tokens || position as u32 >= n_ctx {
                break;
            }
            let token = sampler.sample(&ctx, batch.n_tokens() - 1);
            sampler.accept(token);
            first_token_ms.get_or_insert_with(|| ms(start.elapsed()));
            if self.is_stop(spec, token) {
                finish = Finish::Stop;
                break;
            }

            piece.clear();
            utf8.push(&vocab.token_to_piece(token, false, None), &mut piece);
            if !piece.is_empty() {
                sink(&piece);
                text.push_str(&piece);
            }
            generated += 1;

            batch.clear();
            batch
                .add(token, position, &[0], true)
                .map_err(|e| EngineError::Inference(e.to_string()))?;
            position += 1;
            ctx.decode(&mut batch)
                .map_err(|e| EngineError::Inference(e.to_string()))?;
        }

        piece.clear();
        utf8.finish(&mut piece);
        if !piece.is_empty() {
            sink(&piece);
            text.push_str(&piece);
        }

        Ok(Translation {
            text,
            finish,
            stats: Stats {
                prompt_tokens: prompt_len as u32,
                generated_tokens: generated,
                context_ms,
                prompt_ms,
                first_token_ms,
                generate_ms: ms(generate_start.elapsed()),
            },
        })
    }

    fn count_tokens(&self, text: &str) -> usize {
        self.model
            .vocab()
            .tokenize(text.as_bytes(), false, false)
            .len()
    }

    fn prompt_tokens(&self, request: &Request<'_>) -> Result<usize, EngineError> {
        Ok(self.prompt(request)?.len())
    }

    /// The context size from the config, capped at what the family was
    /// tuned for.
    fn window(&self) -> u32 {
        self.config
            .context_tokens
            .min(self.family.spec().context_tokens)
    }

    fn takes_context(&self) -> bool {
        self.family.spec().takes_context
    }

    fn takes_terms(&self) -> bool {
        self.family.spec().takes_terms
    }
}

/// Facts about a GGUF file, read without loading its weights.
#[derive(Clone, Debug)]
pub struct ModelInfo {
    pub architecture: Option<String>,
    /// The context length the model was trained with, from the metadata.
    pub context_train: Option<u32>,
    /// Number of transformer blocks, from the metadata.
    pub layers: Option<u32>,
    /// SHA-256 of the chat template embedded in the file, if there is one.
    pub template_sha256: Option<String>,
    /// The end-of-generation tokens the file declares, as id and text.
    pub eos: (i32, String),
    pub eot: (i32, String),
}

/// Read a GGUF file's metadata and vocabulary, but no weights.
pub fn inspect(path: &Path) -> Result<ModelInfo, EngineError> {
    let backend = backend(false)?;
    let params = LlamaModelParams::default().with_vocab_only(true);
    let model = LlamaModel::load_from_file(backend, path, &params)
        .map_err(|e| EngineError::Load(format!("{}: {e}", path.display())))?;
    let vocab = model.vocab();
    let describe = |token: LlamaToken| {
        let text = vocab
            .text(token)
            .map(|t| t.to_string_lossy().into_owned())
            .unwrap_or_default();
        (token.0, text)
    };
    // A vocabulary-only load skips most hyperparameters, so the numbers come
    // straight from the metadata, under the architecture's own prefix.
    let architecture = model.meta_val_str("general.architecture").ok();
    let number = |key: &str| {
        let arch = architecture.as_deref()?;
        model
            .meta_val_str(&format!("{arch}.{key}"))
            .ok()?
            .parse()
            .ok()
    };
    Ok(ModelInfo {
        context_train: number("context_length"),
        layers: number("block_count"),
        architecture,
        template_sha256: model
            .meta_val_str("tokenizer.chat_template")
            .ok()
            .map(|t| sha256_hex(t.as_bytes())),
        eos: describe(vocab.eos()),
        eot: describe(vocab.eot()),
    })
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
