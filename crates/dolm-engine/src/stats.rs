/// What a translation job cost.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub prompt_tokens: u32,
    pub generated_tokens: u32,
    /// Creating the context, which allocates the KV cache.
    pub context_ms: f64,
    /// Running the prompt through the model.
    pub prompt_ms: f64,
    /// From the start of the job to the first generated token.
    pub first_token_ms: Option<f64>,
    /// Generating every token after the prompt.
    pub generate_ms: f64,
}

impl Stats {
    /// Generation speed. `None` if nothing was generated.
    pub fn tokens_per_second(&self) -> Option<f64> {
        (self.generated_tokens > 0 && self.generate_ms > 0.0)
            .then(|| f64::from(self.generated_tokens) * 1000.0 / self.generate_ms)
    }

    /// Prompt processing speed. `None` for an empty prompt.
    pub fn prompt_tokens_per_second(&self) -> Option<f64> {
        (self.prompt_tokens > 0 && self.prompt_ms > 0.0)
            .then(|| f64::from(self.prompt_tokens) * 1000.0 / self.prompt_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_need_work_and_time() {
        let s = Stats {
            generated_tokens: 50,
            generate_ms: 2000.0,
            prompt_tokens: 100,
            prompt_ms: 250.0,
            ..Stats::default()
        };
        assert_eq!(s.tokens_per_second(), Some(25.0));
        assert_eq!(s.prompt_tokens_per_second(), Some(400.0));
        assert_eq!(Stats::default().tokens_per_second(), None);
    }
}
