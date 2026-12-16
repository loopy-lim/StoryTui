use super::*;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Lua,
    Js,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Script {
    pub language: Language,
    pub code: String,
}

impl Script {
    pub fn run(&self, text: &str, vars: &mut Vars) -> Result<String, String> {
        if self.code.len() > 32768 || text.len() > 65536 {
            return Err("스크립트 입력 한도 초과".into());
        }
        let deadline = Instant::now() + Duration::from_millis(40);
        let raw = match self.language {
            Language::Js => {
                use rquickjs::{Context, Runtime};
                let runtime = Runtime::new().map_err(|e| e.to_string())?;
                runtime.set_memory_limit(4 * 1024 * 1024);
                runtime.set_max_stack_size(256 * 1024);
                runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
                use rquickjs::context::intrinsic::{Eval, Json};
                let context =
                    Context::custom::<(Eval, Json)>(&runtime).map_err(|e| e.to_string())?;
                let code = format!(
                    "'use strict'; const vars = JSON.parse({}); const result = (function(text,vars){{ {} \n}})({},vars); JSON.stringify([result, vars]);",
                    serde_json::to_string(&serde_json::to_string(vars).unwrap()).unwrap(),
                    self.code,
                    serde_json::to_string(text).unwrap()
                );
                context
                    .with(|ctx| ctx.eval::<String, _>(code))
                    .map_err(|_| {
                        "JS 실행 오류 또는 제한 초과 · RegExp는 모듈 정규식으로 설정하세요."
                            .to_string()
                    })?
            }
            Language::Lua => {
                use mlua::{ChunkMode, HookTriggers, Lua, LuaOptions, StdLib, VmState};
                let lua = Lua::new_with(
                    StdLib::STRING | StdLib::MATH | StdLib::TABLE,
                    LuaOptions::default(),
                )
                .map_err(|e| e.to_string())?;
                let run = || -> mlua::Result<String> {
                    lua.set_memory_limit(4 * 1024 * 1024)?;
                    lua.set_hook(
                        HookTriggers::new().every_nth_instruction(1000),
                        move |_, _| {
                            if Instant::now() >= deadline {
                                return Err(mlua::Error::RuntimeError("timeout".into()));
                            }
                            Ok(VmState::Continue)
                        },
                    )?;
                    let env = lua.create_table()?;
                    for key in [
                        "string", "math", "table", "tonumber", "tostring", "pairs", "ipairs",
                        "type",
                    ] {
                        env.set(key, lua.globals().get::<mlua::Value>(key)?)?;
                    }
                    let table =
                        lua.create_table_from(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))?;
                    env.set("vars", table.clone())?;
                    env.set("text", text)?;
                    let result: String = lua
                        .load(&self.code)
                        .set_mode(ChunkMode::Text)
                        .set_environment(env)
                        .eval()?;
                    let mut values = Vars::new();
                    for entry in table.pairs::<String, String>() {
                        let (k, v) = entry?;
                        if values.len() >= 128 || k.len() > 128 || v.len() > 4096 {
                            return Err(mlua::Error::RuntimeError("limit".into()));
                        }
                        values.insert(k, v);
                    }
                    Ok(serde_json::to_string(&(result, values)).unwrap())
                };
                run().map_err(|_| "Lua 실행 오류 또는 제한 초과".to_string())?
            }
        };
        if raw.len() > 256 * 1024 {
            return Err("스크립트 결과가 너무 큽니다.".into());
        }
        let (output, values): (String, BTreeMap<String, serde_json::Value>) =
            serde_json::from_str(&raw).map_err(|_| "본문 문자열과 변수 객체가 필요합니다.")?;
        let mut next = Vars::new();
        for (key, value) in values {
            let value = match value {
                serde_json::Value::String(v) => v,
                serde_json::Value::Bool(_) | serde_json::Value::Number(_) => value.to_string(),
                _ => return Err("변수는 문자·숫자·참/거짓만 사용할 수 있습니다.".into()),
            };
            next.insert(key, value);
        }
        if output.trim().is_empty() || output.len() > 65536 || !valid_vars(&next) {
            return Err("스크립트 출력 형식 또는 크기 오류".into());
        }
        *vars = next;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pure_hooks_do_not_expose_host_io_and_abort_loops() {
        for (language, valid, denied, endless) in [
            (
                Language::Js,
                "vars.x=1;return text+'!';",
                "return process.env.HOME;",
                "while(true){}",
            ),
            (
                Language::Lua,
                "vars.x='1';return text..'!'",
                "return io.open('x')",
                "while true do end",
            ),
        ] {
            let mut vars = Vars::new();
            let run = |code: &str, vars: &mut Vars| {
                Script {
                    language,
                    code: code.into(),
                }
                .run("문장", vars)
            };
            assert_eq!(run(valid, &mut vars).unwrap(), "문장!");
            assert_eq!(vars["x"], "1");
            assert!(run(denied, &mut vars).is_err());
            assert!(run(endless, &mut vars).is_err());
        }
    }
}
