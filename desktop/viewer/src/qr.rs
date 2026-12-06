//! QR code for the pairing URI, as a module grid the UI paints with
//! `rect_filled` (so each theme can colour and round the modules).

use qrcode::{Color, EcLevel, QrCode};

/// A square grid of modules, `true` = dark.
#[derive(Debug, Clone)]
pub struct QrModules {
    pub n: usize,
    pub dark: Vec<bool>,
}

impl QrModules {
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.dark[y * self.n + x]
    }

    /// Horizontal runs of dark modules per row: `(row, start, len)`. Painting
    /// runs instead of single modules keeps the shape count low.
    pub fn runs(&self) -> Vec<(usize, usize, usize)> {
        let mut out = Vec::new();
        for y in 0..self.n {
            let mut x = 0;
            while x < self.n {
                if self.is_dark(x, y) {
                    let start = x;
                    while x < self.n && self.is_dark(x, y) {
                        x += 1;
                    }
                    out.push((y, start, x - start));
                } else {
                    x += 1;
                }
            }
        }
        out
    }
}

/// Encode `data` (no quiet zone: the UI's padding is the quiet zone). Always
/// drawn dark on light, even in dark themes: phone scanners expect that.
pub fn qr_modules(data: &str) -> anyhow::Result<QrModules> {
    let code = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::M)?;
    let n = code.width();
    let dark = code.to_colors().into_iter().map(|c| c == Color::Dark).collect();
    Ok(QrModules { n, dark })
}

#[cfg(test)]
mod tests {
    #[test]
    fn renders_square_grid() {
        let q = super::qr_modules("mydesk://p?v=1&id=abc").unwrap();
        assert!(q.n >= 21);
        assert_eq!(q.dark.len(), q.n * q.n);
        // The finder pattern's corner module is dark; the ring inside it is light.
        assert!(q.is_dark(0, 0));
        assert!(!q.is_dark(1, 1));
        let dark_count = q.dark.iter().filter(|d| **d).count();
        assert_eq!(q.runs().iter().map(|r| r.2).sum::<usize>(), dark_count);
    }
}
