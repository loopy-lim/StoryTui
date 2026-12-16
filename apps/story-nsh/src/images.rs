use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use story_assets::MAX_MEDIA_BYTES;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageSettings {
    pub webui: bool,
    pub base_url: String,
    pub model: String,
    pub size: String,
    pub style: String,
    pub negative: String,
    pub steps: String,
    pub cfg: String,
    pub seed: String,
}

impl Default for ImageSettings {
    fn default() -> Self {
        Self {
            webui: false,
            base_url: String::new(),
            model: "gpt-image-1".into(),
            size: "1024x1024".into(),
            style: String::new(),
            negative: String::new(),
            steps: "24".into(),
            cfg: "7".into(),
            seed: "-1".into(),
        }
    }
}

pub const SIZES: &[&str] = &[
    "1024x1024",
    "1024x1536",
    "1536x1024",
    "512x512",
    "512x768",
    "768x512",
];

impl ImageSettings {
    fn endpoint(&self, openai: &str, webui: &str) -> Result<String, &'static str> {
        let base = self.base_url.trim().trim_end_matches('/');
        if !crate::settings::valid_endpoint(base) {
            return Err("설정에서 이미지 서버 주소를 확인해 주세요.");
        }
        if self.webui {
            return Ok(format!("{base}/sdapi/v1/{webui}"));
        }
        let prefix = if base.ends_with("/v1") { "" } else { "/v1" };
        Ok(format!("{base}{prefix}/{openai}"))
    }

    fn request(&self, prompt: &str) -> Result<Value, &'static str> {
        let prompt = prompt.trim();
        if prompt.is_empty() || prompt.chars().count() + self.style.chars().count() > 8000 {
            return Err("스타일을 포함해 프롬프트를 1~8000자로 입력하세요.");
        }
        let prompt = [self.style.trim(), prompt]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        if !SIZES.contains(&self.size.as_str()) {
            return Err("이미지 크기를 다시 선택하세요.");
        }
        let model = self.model.trim();
        if self.webui {
            let (width, height) = self.size.split_once('x').unwrap();
            let steps = self
                .steps
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=100).contains(n))
                .ok_or("스텝은 1~100 사이의 정수여야 해요.")?;
            let cfg = self
                .cfg
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|n| (1.0..=30.0).contains(n))
                .ok_or("CFG는 1~30 사이로 입력하세요.")?;
            let seed = self
                .seed
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|n| (-1..=u32::MAX as i64).contains(n))
                .ok_or("시드는 -1 또는 0~4294967295 사이의 정수여야 해요.")?;
            let mut body = json!({
                "prompt": prompt, "negative_prompt": self.negative,
                "width": width.parse::<u32>().unwrap(), "height": height.parse::<u32>().unwrap(),
                "steps": steps, "cfg_scale": cfg, "seed": seed,
                "batch_size": 1, "n_iter": 1, "save_images": false
            });
            if !model.is_empty() {
                body["override_settings"] = json!({"sd_model_checkpoint":model});
                body["override_settings_restore_afterwards"] = json!(true);
            }
            Ok(body)
        } else {
            if model.is_empty() {
                return Err("이미지 모델 ID를 입력하세요.");
            }
            let mut body = json!({"prompt":prompt,"model":model,"size":self.size,"n":1});
            if !model.starts_with("gpt-image-") && !model.starts_with("chatgpt-image-") {
                body["response_format"] = json!("b64_json");
            }
            Ok(body)
        }
    }

    async fn fetch(url: String, body: Option<Value>, key: &str) -> Result<Vec<u8>, &'static str> {
        if !key.trim().is_empty() && !crate::settings::permits_api_key(&url) {
            return Err("원격 이미지 서버에 API 키를 보낼 때는 HTTPS 주소를 사용하세요.");
        }
        let limit = if body.is_some() {
            MAX_MEDIA_BYTES * 4 / 3 + 65536
        } else {
            2 * 1024 * 1024
        };
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(if body.is_some() { 180 } else { 15 }))
            .build()
            .map_err(|_| "이미지 요청을 준비하지 못했어요.")?;
        let mut request = match body {
            Some(body) => client.post(url).json(&body),
            None => client.get(url),
        };
        if !key.trim().is_empty() {
            request = request.bearer_auth(key.trim());
        }
        let mut response = request.send().await.map_err(|e| {
            if e.is_timeout() {
                "이미지 생성 시간이 초과됐어요. 재시도 전에 서버 작업을 확인하세요."
            } else {
                "이미지 서버에 연결하지 못했어요."
            }
        })?;
        match response.status().as_u16() {
            200..=299 => (),
            401 | 403 => return Err("이미지 API 키와 모델 접근 권한을 확인하세요."),
            429 => return Err("이미지 요청 한도 또는 잔액을 확인하세요."),
            400 | 422 => return Err("이미지 모델, 크기, 프롬프트를 확인하세요."),
            404 => return Err("이미지 API 주소와 서버 종류를 확인하세요."),
            _ => return Err("이미지 서버가 요청을 처리하지 못했어요."),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "이미지 응답이 중단됐어요.")?
        {
            if bytes.len() + chunk.len() > limit {
                return Err("이미지 응답이 너무 큽니다.");
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    pub async fn list_models(&self, key: &str) -> Result<Vec<String>, &'static str> {
        let url = self.endpoint("models", "sd-models")?;
        let bytes = Self::fetch(url, None, key).await?;
        let result: Value =
            serde_json::from_slice(&bytes).map_err(|_| "모델 목록이 JSON 형식이 아니에요.")?;
        let (list, field) = if self.webui {
            (result.as_array(), "title")
        } else {
            (result["data"].as_array(), "id")
        };
        let mut ids: Vec<_> = list
            .into_iter()
            .flatten()
            .filter_map(|item| item[field].as_str())
            .filter(|id| {
                !id.trim().is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
            })
            .map(str::to_owned)
            .collect();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            return Err("목록이 없어요. 이미지 모델을 직접 입력하세요.");
        }
        Ok(ids)
    }

    pub async fn generate(&self, prompt: &str, key: &str) -> Result<Vec<u8>, &'static str> {
        #[derive(Deserialize)]
        struct Item {
            b64_json: Option<String>,
        }
        #[derive(Deserialize)]
        struct Images {
            data: Option<Vec<Item>>,
            images: Option<Vec<String>>,
        }
        let url = self.endpoint("images/generations", "txt2img")?;
        let bytes = Self::fetch(url, Some(self.request(prompt)?), key).await?;
        let result: Images =
            serde_json::from_slice(&bytes).map_err(|_| "이미지 응답 형식을 확인하세요.")?;
        drop(bytes);
        let data = if self.webui {
            result
                .images
                .as_ref()
                .and_then(|v| v.first())
                .map(String::as_str)
        } else {
            result
                .data
                .as_ref()
                .and_then(|v| v.first())
                .and_then(|item| item.b64_json.as_deref())
        }
        .ok_or("이미지 데이터가 없어요. URL 대신 base64 응답을 지원하는 서버를 사용하세요.")?;
        let raw = data.split_once(";base64,").map_or(data, |(_, value)| value);
        let image = STANDARD
            .decode(raw)
            .map_err(|_| "이미지 데이터를 읽을 수 없어요.")?;
        if image.is_empty() || image.len() > MAX_MEDIA_BYTES {
            return Err("이미지 파일 크기를 확인하세요.");
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    #[tokio::test]
    async fn never_follows_redirects_or_downloads_untrusted_result_urls() {
        let server = MockServer::start().await;
        let other = MockServer::start().await;
        let config = ImageSettings {
            base_url: server.uri(),
            ..Default::default()
        };
        for response in [
            ResponseTemplate::new(307).insert_header("Location", other.uri().as_str()),
            ResponseTemplate::new(200).set_body_json(json!({"data":[{"url":other.uri()}]})),
            ResponseTemplate::new(200).set_body_json(json!({"data":[{"b64_json":"!"}]})),
            ResponseTemplate::new(401).set_body_string("private-details"),
        ] {
            server.reset().await;
            Mock::given(method("POST"))
                .respond_with(response)
                .mount(&server)
                .await;
            let error = config.generate("test", "fixture-key").await.unwrap_err();
            assert!(!error.contains("private-details"));
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
        }
        assert!(other.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn refuses_invalid_parameters_and_credential_bearing_addresses() {
        let config = ImageSettings {
            webui: true,
            cfg: "NaN".into(),
            ..Default::default()
        };
        assert!(config.request("test").is_err());
        assert!(config.request("  ").is_err());
        for address in [
            "file:///tmp/server",
            "https://user:pass@host",
            "https://host/?key=secret",
        ] {
            assert!(!crate::settings::valid_endpoint(address));
        }
        assert!(!crate::settings::permits_api_key("http://example.com"));
        assert!(crate::settings::permits_api_key("http://[::1]:7860"));
    }
}
