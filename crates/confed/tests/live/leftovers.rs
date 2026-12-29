use crate::checker::{next_page, report, Raw};
use crate::site::Site;
use crate::test_space::{PREFIX, SCALE_KEY};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SWEEP_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

#[tokio::test]
#[ignore = "slow"]
async fn sweep() {
    let Some(site) = Site::from_env() else { return };
    let raw = Raw::new(&site).unwrap();
    let mut path = Some("api/v2/spaces?limit=250".to_string());
    let mut deleted = 0;
    while let Some(route) = path {
        let (status, page) = raw.get(&route).await.unwrap();
        assert_eq!(status, 200, "{page}");
        for space in page["results"].as_array().cloned().unwrap_or_default() {
            let key = space["key"].as_str().unwrap_or_default();
            let created = space["createdAt"].as_str().and_then(age);
            let kept = key == SCALE_KEY;
            if key.starts_with(PREFIX) && !kept && created.is_some_and(|age| age > SWEEP_AFTER) {
                let (status, body) = raw.delete(&format!("rest/api/space/{key}")).await.unwrap();
                assert!(
                    status < 300 || status == 404,
                    "deleting {key}: {status} {body}"
                );
                deleted += 1;
            }
        }
        path = next_page(&page);
    }
    eprintln!("swept {deleted} test space(s)");
    report();
}

fn age(when: &str) -> Option<Duration> {
    let then = chrono::DateTime::parse_from_rfc3339(when).ok()?;
    let then = UNIX_EPOCH + Duration::from_secs(u64::try_from(then.timestamp()).ok()?);
    SystemTime::now().duration_since(then).ok()
}
