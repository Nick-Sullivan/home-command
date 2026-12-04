//! Channel titles as named on the device:
//! `configManager.cgi?action=getConfig&name=ChannelTitle`, lines like
//! `table.ChannelTitle[0].Name=Garage`.

use super::client::{DahuaClient, DahuaError};
use super::info::parse_kv;

/// (1-based channel, title), in channel order.
pub fn parse(body: &str) -> Vec<(u32, String)> {
    let mut titles: Vec<(u32, String)> = parse_kv(body)
        .into_iter()
        .filter_map(|(k, v)| {
            let index = k
                .strip_prefix("table.ChannelTitle[")?
                .strip_suffix("].Name")?;
            Some((index.parse::<u32>().ok()? + 1, v))
        })
        .collect();
    titles.sort();
    titles
}

pub async fn fetch(client: &DahuaClient) -> Result<Vec<(u32, String)>, DahuaError> {
    let body = client
        .get_text("/cgi-bin/configManager.cgi?action=getConfig&name=ChannelTitle")
        .await?;
    Ok(parse(&body))
}
