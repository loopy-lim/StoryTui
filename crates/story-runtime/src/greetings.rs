use std::io::Read;
use story_model::StoryPack;

pub fn alternatives(pack: &StoryPack) -> Vec<String> {
    let dir = pack.pack_root.join("greetings");
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return vec![];
    }
    let mut remaining = 1024 * 1024;
    let mut texts = Vec::new();
    for index in 1..=64 {
        let path = dir.join(format!("{index}.md"));
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            break;
        }
        let Ok(file) = std::fs::File::open(path) else {
            break;
        };
        let mut text = String::new();
        let limit = remaining.min(128 * 1024);
        if file.take(limit + 1).read_to_string(&mut text).is_err()
            || text.len() as u64 > limit
            || text.trim().is_empty()
        {
            break;
        }
        remaining -= text.len() as u64;
        texts.push(text);
    }
    texts
}

pub fn label(text: &str) -> String {
    text.trim()
        .lines()
        .next()
        .unwrap_or("대체 오프닝")
        .chars()
        .take(40)
        .collect()
}
