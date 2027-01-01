pub mod client;
pub mod cooldown;
pub mod gc;
pub mod gdpr;
pub mod steam;
pub mod store;

/// An error with its causes, leaving out causes that an earlier part already spelled out.
pub fn explain(error: &anyhow::Error) -> String {
    let mut text = String::new();
    for part in error.chain().map(|e| e.to_string()) {
        if text.is_empty() {
            text = part;
        } else if !text.contains(&part) {
            text = format!("{text}: {part}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    #[test]
    fn says_each_cause_once() {
        #[derive(Debug, thiserror::Error)]
        #[error("Network error: {0}")]
        struct Outer(#[source] std::io::Error);
        let error = anyhow::Error::from(Outer(std::io::Error::other("closed"))).context("could not log in");
        assert_eq!(format!("{error:#}"), "could not log in: Network error: closed: closed");
        assert_eq!(super::explain(&error), "could not log in: Network error: closed");
    }
}
