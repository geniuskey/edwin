//! Browser actions as OpenAI-style function tools. The executor in
//! [`super::Browser::execute`] runs them by name.

use serde_json::{Value, json};

fn target(desc: &str, coordinates: bool) -> Value {
    if coordinates {
        json!({
            "type": "object",
            "description": format!("{desc} Either {{\"type\": \"ref\", \"ref\": \"ref_12\"}} for an element from read_page or find, or {{\"type\": \"coordinate\", \"x\": 640, \"y\": 320}} in screenshot pixels."),
            "properties": {
                "type": {"type": "string", "enum": ["ref", "coordinate"]},
                "ref": {"type": "string"},
                "x": {"type": "integer"},
                "y": {"type": "integer"}
            },
            "required": ["type"]
        })
    } else {
        json!({
            "type": "object",
            "description": format!("{desc} {{\"type\": \"ref\", \"ref\": \"ref_12\"}} for an element from read_page or find."),
            "properties": {
                "type": {"type": "string", "enum": ["ref"]},
                "ref": {"type": "string"}
            },
            "required": ["type", "ref"]
        })
    }
}

fn tab_id() -> Value {
    json!({"type": "string", "description": "Tab to act on (e.g. \"tab-2\"). Defaults to the active tab."})
}

fn func(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": {"type": "object", "properties": properties, "required": required}
        }
    })
}

/// The tools offered to the model. `vision`: the model can read screenshots,
/// so screenshot/zoom and coordinate targets are offered.
pub fn definitions(vision: bool) -> Vec<Value> {
    let v = vision;
    let mut tools = vec![
        func(
            "navigate",
            "Open a URL in the tab, or pass \"back\", \"forward\" or \"reload\". URLs without a scheme get https://. Only http and https are allowed.",
            json!({"url": {"type": "string"}, "tab_id": tab_id()}),
            &["url"],
        ),
        func(
            "read_page",
            "List the page's elements, one per line, such as `button \"Send\" [ref_7]` or `textbox \"Search\" value=\"rust\" [ref_3]`. Use the [ref_N] handles as targets in other tools. Refs stay valid until the page navigates. By default only elements in the viewport are listed.",
            json!({
                "filter": {"type": "string", "enum": ["interactive", "all"], "description": "\"interactive\": only controls. \"all\": also elements outside the viewport. Omit for visible elements."},
                "ref": {"type": "string", "description": "List only this element's subtree."},
                "depth": {"type": "integer", "description": "Maximum tree depth (default 15)."},
                "tab_id": tab_id()
            }),
            &[],
        ),
        func(
            "find",
            "Find up to 20 elements matching a description (\"search box\", \"로그인 버튼\"), in the same format as read_page.",
            json!({"query": {"type": "string"}, "tab_id": tab_id()}),
            &["query"],
        ),
        func(
            "get_page_text",
            "Return the page's visible text, main content first. Best for reading articles, lists and results.",
            json!({"tab_id": tab_id()}),
            &[],
        ),
        func(
            "left_click",
            "Click an element.",
            json!({
                "target": target("What to click.", v),
                "modifiers": {"type": "string", "description": "Keys to hold, e.g. \"ctrl\" or \"ctrl+shift\"."},
                "tab_id": tab_id()
            }),
            &["target"],
        ),
        func(
            "double_click",
            "Double-click an element.",
            json!({"target": target("What to double-click.", v), "tab_id": tab_id()}),
            &["target"],
        ),
        func(
            "right_click",
            "Right-click an element (context menu).",
            json!({"target": target("What to right-click.", v), "tab_id": tab_id()}),
            &["target"],
        ),
        func(
            "hover",
            "Move the mouse over an element, e.g. to open a menu.",
            json!({"target": target("What to hover.", v), "tab_id": tab_id()}),
            &["target"],
        ),
        func(
            "type",
            "Type text at the focused element. Click the input first. Does not press Enter.",
            json!({"text": {"type": "string"}, "tab_id": tab_id()}),
            &["text"],
        ),
        func(
            "key",
            "Press keys: one key (\"Enter\", \"Escape\", \"Tab\"), a chord (\"ctrl+a\") or a space-separated sequence (\"Backspace Backspace\").",
            json!({
                "text": {"type": "string"},
                "repeat": {"type": "integer", "description": "Times to repeat (1-100)."},
                "tab_id": tab_id()
            }),
            &["text"],
        ),
        func(
            "form_input",
            "Set a form field's value directly: text for inputs, an option's value or label for selects, true/false for checkboxes.",
            json!({
                "target": target("The field.", false),
                "value": {"type": ["string", "number", "boolean"]},
                "tab_id": tab_id()
            }),
            &["target", "value"],
        ),
        func(
            "scroll",
            "Scroll the page or the scrollable area under the target.",
            json!({
                "scroll_direction": {"type": "string", "enum": ["up", "down", "left", "right"]},
                "scroll_amount": {"type": "integer", "description": "Wheel notches, 1-10 (default 3)."},
                "target": target("Where to scroll. Omit for the middle of the page.", v),
                "tab_id": tab_id()
            }),
            &["scroll_direction"],
        ),
        func(
            "scroll_to",
            "Scroll an element into view.",
            json!({"target": target("The element.", false), "tab_id": tab_id()}),
            &["target"],
        ),
        func(
            "wait",
            "Wait for the page, up to 30 seconds.",
            json!({"duration": {"type": "number", "description": "Seconds."}, "tab_id": tab_id()}),
            &["duration"],
        ),
        func(
            "new_tab",
            "Open a new empty tab and make it active.",
            json!({}),
            &[],
        ),
        func("list_tabs", "List open tabs.", json!({}), &[]),
        func(
            "switch_tab",
            "Make a tab active.",
            json!({"tab_id": {"type": "string"}}),
            &["tab_id"],
        ),
        func(
            "close_tab",
            "Close a tab.",
            json!({"tab_id": {"type": "string"}}),
            &["tab_id"],
        ),
    ];
    if vision {
        tools.insert(
            3,
            func(
                "screenshot",
                "Take a screenshot of the tab's viewport. Coordinates in other tools are pixels of this image.",
                json!({"tab_id": tab_id()}),
                &[],
            ),
        );
        tools.insert(
            4,
            func(
                "zoom",
                "Screenshot a region [x0, y0, x1, y1] (screenshot pixels) enlarged, to read small text. Coordinates stay in full-screenshot pixels.",
                json!({
                    "region": {"type": "array", "items": {"type": "integer"}, "minItems": 4, "maxItems": 4},
                    "tab_id": tab_id()
                }),
                &["region"],
            ),
        );
        tools.push(func(
            "left_click_drag",
            "Press at one point, drag to another and release.",
            json!({
                "from": target("Start point.", true),
                "target": target("End point.", true),
                "tab_id": tab_id()
            }),
            &["from", "target"],
        ));
    }
    tools.push(func(
        "ask_user",
        "Ask the person using Edwin a question and wait for the answer. Use it when you need information only they have, when a choice is theirs to make, or when they must act in the browser themselves, above all to sign in (reason \"login\"). Write the question in the user's language.",
        json!({
            "question": {"type": "string"},
            "reason": {"type": "string", "enum": ["login", "choice", "info"]}
        }),
        &["question"],
    ));
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_sets() {
        let names = |v: bool| -> Vec<String> {
            definitions(v)
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_string())
                .collect()
        };
        assert!(names(true).contains(&"screenshot".to_string()));
        assert!(!names(false).contains(&"screenshot".to_string()));
        assert!(!names(false).contains(&"left_click_drag".to_string()));
        assert!(names(false).contains(&"ask_user".to_string()));
        // Names must fit the OpenAI pattern.
        let re = regex::Regex::new("^[a-zA-Z0-9_-]{1,64}$").unwrap();
        assert!(names(true).iter().all(|n| re.is_match(n)));
    }
}
