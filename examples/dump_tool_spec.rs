fn main() {
    println!(
        "{}",
        serde_json::to_string_pretty(&opentool_server_word::tool_description())
            .expect("serialize tool specification")
    );
}
