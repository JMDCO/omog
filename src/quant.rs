use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuantInfo {
    pub label: String,
    pub is_mmproj: bool,
    pub bits_per_weight: f32,
}

const KNOWN_QUANTS: &[(&str, f32)] = &[
    ("IQ1_S", 1.56),
    ("IQ1_M", 1.75),
    ("IQ2_XXS", 2.06),
    ("IQ2_XS", 2.31),
    ("IQ2_S", 2.50),
    ("IQ2_M", 2.70),
    ("Q2_K_S", 2.96),
    ("Q2_K", 3.15),
    ("IQ3_XXS", 3.06),
    ("IQ3_XS", 3.30),
    ("IQ3_S", 3.44),
    ("IQ3_M", 3.66),
    ("Q3_K_S", 3.50),
    ("Q3_K_M", 3.89),
    ("Q3_K_L", 4.27),
    ("IQ4_XS", 4.25),
    ("IQ4_NL", 4.50),
    ("Q4_0", 4.50),
    ("Q4_1", 5.00),
    ("Q4_K_S", 4.58),
    ("Q4_K_M", 4.85),
    ("Q5_0", 5.50),
    ("Q5_1", 6.00),
    ("Q5_K_S", 5.54),
    ("Q5_K_M", 5.69),
    ("Q6_K", 6.56),
    ("Q8_0", 8.50),
    ("FP8", 8.00),
    ("F16", 16.00),
    ("FP16", 16.00),
    ("BF16", 16.00),
    ("F32", 32.00),
    ("FP32", 32.00),
];

pub fn parse_quant_label(input: &str) -> Option<QuantInfo> {
    let lower = input.to_ascii_lowercase();
    let is_mmproj = lower.contains("mmproj");
    let upper = input.to_ascii_uppercase().replace(['-', '.'], "_");

    for (pat, bpw) in KNOWN_QUANTS {
        if has_token(&upper, pat) {
            let label = if is_mmproj {
                format!("mmproj-{pat}")
            } else {
                (*pat).to_string()
            };
            return Some(QuantInfo {
                label,
                is_mmproj,
                bits_per_weight: *bpw,
            });
        }
    }

    if is_mmproj {
        return Some(QuantInfo {
            label: "mmproj".to_string(),
            is_mmproj: true,
            bits_per_weight: 16.0,
        });
    }

    None
}

fn has_token(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let before_ok = abs == 0 || !haystack.as_bytes()[abs - 1].is_ascii_alphanumeric();
        let after_idx = abs + needle.len();
        let after_ok =
            after_idx == haystack.len() || !haystack.as_bytes()[after_idx].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

pub fn estimate_vram_gb(size_bytes: u64) -> f32 {
    let gib = size_bytes as f32 / (1024.0 * 1024.0 * 1024.0);
    ((gib * 1.12) * 10.0).round() / 10.0
}

pub fn estimate_kv_gb_per_8k(size_bytes: u64) -> f32 {
    let gib = size_bytes as f32 / (1024.0 * 1024.0 * 1024.0);
    let est = (gib * 0.06).clamp(0.25, 16.0);
    (est * 100.0).round() / 100.0
}

pub fn estimate_vram_and_kv(size_bytes: u64, _quant: Option<&str>) -> (f32, f32) {
    (estimate_vram_gb(size_bytes), estimate_kv_gb_per_8k(size_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_common_quants() {
        assert_eq!(parse_quant_label("Qwen3-32B-Q4_K_M.gguf").unwrap().label, "Q4_K_M");
        assert_eq!(parse_quant_label("unsloth/Llama-4-Scout-IQ4_XS.gguf").unwrap().label, "IQ4_XS");
        assert_eq!(parse_quant_label("model-BF16-00001-of-00004.safetensors").unwrap().label, "BF16");
        assert_eq!(parse_quant_label("mmproj-model-f16.gguf").unwrap().label, "mmproj-F16");
        assert!(parse_quant_label("README.md").is_none());
    }
}
