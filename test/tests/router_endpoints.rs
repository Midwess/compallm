use router::handler::protocol::get_protocol;

const PROVIDER_ENDPOINTS: [&str; 7] = [
    "/v1/chat/completions",
    "/v1/responses",
    "/v1/messages",
    "/api/chat",
    "/v1beta/models/gemini-2.5-flash:generateContent",
    "/v1beta/models/gemini-2.5-flash:streamGenerateContent",
    "/v1/models/gemini-2.5-flash:generateContent",
];

const OTHER_TARGETS: [&str; 11] = [
    "/",
    "/llm",
    "/llm/v1/models",
    "/api/peer",
    "/v1/chat/completions/extra",
    "/v1/chat/completion",
    "/api/chats",
    "/v1beta/models/gemini-2.5-flash:countTokens",
    "/v1beta/models/:generateContent",
    "/v1beta/models/gemini/2.5-flash:generateContent",
    "/v1beta/models/gemini-2.5-flash",
];

#[test]
fn the_provider_endpoints_are_llm_targets_with_a_protocol() {
    for path in PROVIDER_ENDPOINTS {
        assert!(router::is_llm_target(path), "{path} is an LLM target");
        assert!(get_protocol(path).is_some(), "{path} has a protocol");
    }
}

#[test]
fn the_provider_endpoints_are_recognized_in_an_absolute_target() {
    for path in PROVIDER_ENDPOINTS {
        let target = format!("http://localhost:8080{path}");
        assert!(router::is_llm_target(&target), "{target} is an LLM target");
    }
}

#[test]
fn the_provider_endpoints_ignore_the_query_string() {
    for path in PROVIDER_ENDPOINTS {
        let target = format!("{path}?stream=true");
        assert!(router::is_llm_target(&target), "{target} is an LLM target");
        assert_eq!(get_protocol(&target), get_protocol(path));
    }
}

#[test]
fn the_other_targets_are_not_llm_targets() {
    for path in OTHER_TARGETS {
        assert!(!router::is_llm_target(path), "{path} is not an LLM target");
        assert!(get_protocol(path).is_none(), "{path} has no protocol");
    }
}
