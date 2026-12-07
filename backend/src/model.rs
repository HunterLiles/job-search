use crate::AppResult;
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::{bert, t5};
use regex::Regex;
use reqwest::blocking::Client;
use serde::de::DeserializeOwned;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokenizers::{Tokenizer, TruncationParams};

const MINILM: Assets = Assets {
    directory: "minilm",
    repo: "sentence-transformers/all-MiniLM-L6-v2",
    revision: "1110a243fdf4706b3f48f1d95db1a4f5529b4d41",
    sizes: [612, 466_247, 90_868_376],
};

const FLAN: Assets = Assets {
    directory: "flan-t5",
    repo: "google/flan-t5-base",
    revision: "7bcac572ce56db69c1ea7c8af255c5d7c9672fc2",
    sizes: [1_404, 2_424_064, 990_345_061],
};

struct Assets {
    directory: &'static str,
    repo: &'static str,
    revision: &'static str,
    sizes: [u64; 3],
}

impl Assets {
    fn load<C: DeserializeOwned>(
        self,
        http: &Client,
        stopping: &AtomicBool,
        max_tokens: usize,
    ) -> AppResult<(C, Tokenizer, VarBuilder<'static>)> {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("models")
            .join(self.directory);
        fs::create_dir_all(&directory)?;
        for (name, size) in ["config.json", "tokenizer.json", "model.safetensors"]
            .into_iter()
            .zip(self.sizes)
        {
            let path = directory.join(name);
            if fs::metadata(&path)
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() == size)
            {
                continue;
            }
            println!("Downloading {}/{}", self.repo, name);
            let url = format!(
                "https://huggingface.co/{}/resolve/{}/{}",
                self.repo, self.revision, name
            );
            let mut response = http
                .get(url)
                .timeout(Duration::from_secs(15 * 60))
                .send()?
                .error_for_status()?
                .take(size + 1);
            let mut temporary = tempfile::NamedTempFile::new_in(&directory)?;
            let mut buffer = [0; 64 * 1024];
            let mut written = 0;
            loop {
                if stopping.load(Ordering::Relaxed) {
                    return Err("Model download interrupted".into());
                }
                let read = response.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                temporary.write_all(&buffer[..read])?;
                written += read as u64;
            }
            if written != size {
                return Err(format!("Unexpected file size for {}/{}", self.repo, name).into());
            }
            temporary.persist(path)?;
        }

        let config = serde_json::from_slice(&fs::read(directory.join("config.json"))?)?;
        let mut tokenizer = Tokenizer::from_file(directory.join("tokenizer.json"))?;
        tokenizer.with_padding(None);
        tokenizer.with_truncation(Some(TruncationParams {
            max_length: max_tokens,
            ..Default::default()
        }))?;
        let weights = VarBuilder::from_buffered_safetensors(
            fs::read(directory.join("model.safetensors"))?,
            DType::F32,
            &Device::Cpu,
        )?;
        Ok((config, tokenizer, weights))
    }
}

pub struct MiniLm {
    model: bert::BertModel,
    tokenizer: Tokenizer,
}

impl MiniLm {
    pub fn load(http: &Client, stopping: &AtomicBool) -> AppResult<Self> {
        let (config, tokenizer, weights) = MINILM.load(http, stopping, 256)?;
        let model = bert::BertModel::load(weights, &config)?;
        Ok(Self { model, tokenizer })
    }

    pub fn embed(&self, text: &str) -> AppResult<Vec<f32>> {
        let encoded = self.tokenizer.encode(text, true)?;
        let ids = Tensor::new(encoded.get_ids(), &Device::Cpu)?.unsqueeze(0)?;
        let types = Tensor::new(encoded.get_type_ids(), &Device::Cpu)?.unsqueeze(0)?;
        // Each unpadded sequence contains only tokens that participate in mean pooling.
        let mut embedding = self
            .model
            .forward(&ids, &types, None)?
            .mean(1)?
            .squeeze(0)?
            .to_vec1::<f32>()?;
        let norm = embedding
            .iter()
            .map(|value| value * value)
            .sum::<f32>()
            .sqrt();
        for value in &mut embedding {
            *value /= norm;
        }
        Ok(embedding)
    }
}

pub struct Flan {
    model: t5::T5ForConditionalGeneration,
    tokenizer: Tokenizer,
    start: Tensor,
    choices: Vec<usize>,
}

static DUTIES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|\byou will\s+)(?:build|develop|design|implement|analy[sz]e|write|research|prototype|maintain|test|optimi[sz]e|collaborate|support)\b").unwrap()
});
static QUALIFICATIONS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:enrolled|pursuing|graduat\w+ between|experience with|proficien\w+|familiarity with|working knowledge)\b",
        r"|\b(?:base pay|salary|compensation|wages?|pay range)\b[^!?]{0,100}\$\s*\d",
        r"|^\$\s*\d[\d,.]*\s*(?:to|[–-])\s*\$\s*\d",
    )).unwrap()
});
static BOILERPLATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:sms|reply (?:help|stop)|privacy policy|equal opportunity|reasonable accommodation|internship program offers)\b").unwrap()
});

pub fn duty_excerpt(line: &str) -> bool {
    DUTIES.is_match(line.trim()) && !BOILERPLATE.is_match(line)
}

impl Flan {
    pub fn load(http: &Client, stopping: &AtomicBool) -> AppResult<Self> {
        let (mut config, tokenizer, weights) = FLAN.load::<t5::Config>(http, stopping, 512)?;
        config.use_cache = false;
        let model = t5::T5ForConditionalGeneration::load(weights, &config)?;
        let start = config.decoder_start_token_id.unwrap_or(config.pad_token_id) as u32;
        let start = Tensor::new(&[[start]], &Device::Cpu)?;
        let mut choices = Vec::new();
        for number in 1..=6 {
            let choice = tokenizer.encode(number.to_string(), false)?;
            let [id] = choice.get_ids() else {
                return Err("Expected a single FLAN-T5 token per option".into());
            };
            choices.push(*id as usize);
        }
        Ok(Self {
            model,
            tokenizer,
            start,
            choices,
        })
    }

    fn choose(&mut self, prompt: &str, count: usize) -> AppResult<usize> {
        let encoded = self.tokenizer.encode(prompt, true)?;
        let input = Tensor::new(encoded.get_ids(), &Device::Cpu)?.unsqueeze(0)?;
        let logits = self
            .model
            .forward(&input, &self.start)?
            .squeeze(0)?
            .to_vec1::<f32>()?;
        Ok((0..count)
            .max_by(|&left, &right| {
                logits[self.choices[left]].total_cmp(&logits[self.choices[right]])
            })
            .expect("at least one option"))
    }

    pub fn specialization_score(&mut self, title: &str, description: &str) -> AppResult<f32> {
        let duties: Vec<_> = description
            .lines()
            .filter(|line| duty_excerpt(line))
            .take(5)
            .collect();
        let context = if duties.is_empty() {
            description.to_owned()
        } else {
            duties.join("\n")
        };
        let context = context.chars().take(1400).collect::<String>();
        let prompt = format!(
            "Which field best describes the primary work in this job? Answer with the number.\n\
             1. Graphics or rendering\n2. Systems programming or robotics\n3. Software development\n\
             4. Data or machine learning\n5. Applied mathematics or statistics\n6. Other\n\
             Job: {title}\n{context}"
        );
        Ok(match self.choose(&prompt, 6)? {
            0 | 1 | 4 => 5.0,
            2 | 3 => 3.0,
            _ => 0.0,
        })
    }

    pub fn describe(&mut self, title: &str, description: &str) -> AppResult<String> {
        let sentences = description
            .lines()
            .flat_map(|line| line.split(". "))
            .map(str::trim)
            .filter(|line| {
                (32..=230).contains(&line.chars().count())
                    && !line.ends_with(':')
                    && !BOILERPLATE.is_match(line)
            })
            .collect::<Vec<_>>();
        let mut excerpts = sentences
            .iter()
            .copied()
            .filter(|line| duty_excerpt(line))
            .take(6)
            .collect::<Vec<_>>();
        if excerpts.is_empty() {
            excerpts.extend(sentences.iter().copied().take(6));
        }
        let excerpt = match excerpts.as_slice() {
            [] => description.chars().take(230).collect::<String>(),
            [only] => (*only).to_owned(),
            _ => {
                let mut prompt = format!(
                    "Which excerpt best describes the work for {title}? Answer with the number.\n"
                );
                for (index, line) in excerpts.iter().enumerate() {
                    prompt.push_str(&format!("{}. {line}\n", index + 1));
                }
                excerpts[self.choose(&prompt, excerpts.len())?].to_owned()
            }
        };
        let mut summary = sentence(&excerpt);
        if let Some(qualification) = sentences.into_iter().find(|line| {
            *line != excerpt && !excerpt.contains(line) && QUALIFICATIONS.is_match(line)
        }) {
            summary.push(' ');
            summary.push_str(&sentence(qualification));
        }
        Ok(summary)
    }
}

fn sentence(text: &str) -> String {
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    text
}
