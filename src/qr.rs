use qrcode::{EcLevel, QrCode, render::svg};

pub const MAX_QR_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrError {
    Empty,
    TooLarge,
    EncodeFailed(String),
}

impl std::fmt::Display for QrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "QR payload must not be empty"),
            Self::TooLarge => write!(f, "QR payload exceeds {MAX_QR_BYTES} bytes"),
            Self::EncodeFailed(msg) => write!(f, "failed to encode QR: {msg}"),
        }
    }
}

impl std::error::Error for QrError {}

/// Render UTF-8 text into a standalone high-contrast SVG QR code.
/// Uses EcLevel::M for screen-scan resilience, falling back to EcLevel::L for dense payloads.
pub fn render_svg(text: &str) -> Result<String, QrError> {
    if text.is_empty() {
        return Err(QrError::Empty);
    }
    if text.len() > MAX_QR_BYTES {
        return Err(QrError::TooLarge);
    }

    let bytes = text.as_bytes();
    let code = QrCode::with_error_correction_level(bytes, EcLevel::M)
        .or_else(|_| QrCode::with_error_correction_level(bytes, EcLevel::L))
        .map_err(|e| QrError::EncodeFailed(e.to_string()))?;

    let svg = code
        .render::<svg::Color<'_>>()
        .quiet_zone(true)
        .min_dimensions(256, 256)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build();

    Ok(svg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_svg() {
        let svg = render_svg("https://example.com/checkin?code=abc123").unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
    }

    #[test]
    fn rejects_empty_and_oversized_payloads() {
        assert_eq!(render_svg(""), Err(QrError::Empty));
        let oversized = "a".repeat(MAX_QR_BYTES + 1);
        assert_eq!(render_svg(&oversized), Err(QrError::TooLarge));
    }

    #[test]
    fn falls_back_to_low_ec_for_dense_payloads() {
        // ~2500 bytes exceeds EcLevel::M capacity (2331 B) but fits EcLevel::L (2953 B).
        let dense = "x".repeat(2500);
        let svg = render_svg(&dense).unwrap();
        assert!(svg.contains("<svg"));
    }
}
