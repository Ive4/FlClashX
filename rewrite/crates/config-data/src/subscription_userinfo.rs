use std::fmt;

pub const HEADER: &str = "subscription-userinfo";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SubscriptionUserinfo {
    pub upload: u64,
    pub download: u64,
    pub total: u64,
    pub expire: u64,
}

impl SubscriptionUserinfo {
    pub fn parse(value: &str) -> Option<Self> {
        let mut usage = Self::default();
        let mut reported = false;
        for (key, value) in value.split(';').filter_map(|field| field.split_once('=')) {
            let field = match key.trim().to_ascii_lowercase().as_str() {
                "upload" => &mut usage.upload,
                "download" => &mut usage.download,
                "total" => &mut usage.total,
                "expire" => &mut usage.expire,
                _ => continue,
            };
            let value = value.trim();
            if let Ok(bytes) = value.parse::<u64>() {
                *field = bytes;
            } else if let Ok(number) = value.parse::<f64>() {
                if !number.is_finite() || number < 0.0 {
                    continue;
                }
                *field = number as u64;
            } else {
                continue;
            }
            reported = true;
        }
        reported.then_some(usage)
    }
}

impl fmt::Display for SubscriptionUserinfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "upload={}; download={}; total={}; expire={}",
            self.upload, self.download, self.total, self.expire
        )
    }
}
