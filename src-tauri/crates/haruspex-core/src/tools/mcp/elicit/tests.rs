use super::*;

fn request(message: &str, schema: Value, order: &[&str]) -> McpInputRequest {
    McpInputRequest {
        key: "q1".into(),
        payload: json!({
            "method": "elicitation/create",
            "params": { "message": message, "requestedSchema": schema },
        }),
        field_order: order.iter().map(|s| s.to_string()).collect(),
    }
}

/// A form with one field, `name`.
fn one(message: &str, name: &str, field: Value, required: bool) -> McpInputRequest {
    let required: Vec<&str> = if required { vec![name] } else { vec![] };
    request(
        message,
        json!({ "type": "object", "properties": { name: field }, "required": required }),
        &[name],
    )
}

fn step(r: &McpInputRequest, answers: &[&str]) -> Result<McpQuestionStep, String> {
    let answers: Vec<String> = answers.iter().map(|s| s.to_string()).collect();
    next(r, "Tracker", &answers)
}

fn asks(r: &McpInputRequest, answers: &[&str]) -> UserQuestionRequest {
    match step(r, answers).unwrap() {
        McpQuestionStep::Ask { question } => *question,
        done => panic!("expected a question, got {done:?}"),
    }
}

fn reply(r: &McpInputRequest, answers: &[&str]) -> Value {
    match step(r, answers).unwrap() {
        McpQuestionStep::Done { response } => response,
        ask => panic!("expected a reply, got {ask:?}"),
    }
}

fn accept(content: Value) -> Value {
    json!({ "action": "accept", "content": content })
}

#[test]
fn an_answer_goes_back_under_the_field_the_server_named() {
    let r = one(
        "Which project?",
        "project",
        json!({ "type": "string", "title": "Project" }),
        true,
    );
    let q = asks(&r, &[]);
    assert_eq!(q.question, "Which project?");
    assert_eq!(q.asked_by.as_deref(), Some("Tracker"));
    assert_eq!(q.decline.as_deref(), Some(DECLINE));
    assert!(q.options.is_empty());
    assert_eq!(q.body, None);
    assert_eq!(
        reply(&r, &[" haruspex "]),
        accept(json!({ "project": "haruspex" }))
    );
}

#[test]
fn a_field_the_message_does_not_name_is_named_after_it() {
    let email = json!({ "type": "string", "format": "email", "description": "For the receipt" });
    let r = one("I need one more thing", "contact_email", email, true);
    let q = asks(&r, &[]);
    assert_eq!(q.question, "I need one more thing. Contact email:");
    assert_eq!(
        q.body.as_deref(),
        Some("For the receipt\n\nIt has to be an email address.")
    );
}

#[test]
fn a_title_inside_another_word_is_not_named() {
    let text = json!({ "type": "string" });
    let r = one("Rename the file", "name", text.clone(), true);
    assert_eq!(asks(&r, &[]).question, "Rename the file. Name:");
    let r = one("What is its project name?", "project_name", text, true);
    assert_eq!(asks(&r, &[]).question, "What is its project name?");
}

#[test]
fn only_the_first_line_of_a_long_message_is_the_heading() {
    let r = one(
        "Which project?\n\nI found two.",
        "project",
        json!({ "type": "string" }),
        true,
    );
    let q = asks(&r, &[]);
    assert_eq!(q.question, "Which project?");
    assert_eq!(q.body.as_deref(), Some("I found two."));
}

#[test]
fn an_answer_that_does_not_fit_is_asked_for_again() {
    let field = json!({ "type": "integer", "minimum": 1, "maximum": 10 });
    let r = one("How many copies?", "copies", field, true);
    assert_eq!(
        asks(&r, &[]).body.as_deref(),
        Some("It has to be a whole number from 1 to 10.")
    );
    for wrong in ["three", "11", "0", "2.5"] {
        assert_eq!(
            asks(&r, &[wrong]).question,
            "It has to be a whole number from 1 to 10. How many copies?"
        );
    }
    assert_eq!(
        reply(&r, &["three", "11", "4"]),
        accept(json!({ "copies": 4 }))
    );
}

#[test]
fn a_number_keeps_its_fraction() {
    let r = one("Rate?", "rate", json!({ "type": "number" }), true);
    assert_eq!(reply(&r, &["2.5"]), accept(json!({ "rate": 2.5 })));
    assert_eq!(reply(&r, &["-3"]), accept(json!({ "rate": -3 })));
    for wrong in ["inf", "NaN", ""] {
        asks(&r, &[wrong]);
    }
}

#[test]
fn text_is_held_to_its_length_and_format() {
    let text = |schema: Value| one("Value?", "value", schema, true);
    let short = text(json!({ "type": "string", "minLength": 2, "maxLength": 3 }));
    asks(&short, &["é"]);
    asks(&short, &["abcd"]);
    assert_eq!(reply(&short, &["éé"]), accept(json!({ "value": "éé" })));

    let fits = |format: &str, good: &[&str], bad: &[&str]| {
        let r = text(json!({ "type": "string", "format": format }));
        for g in good {
            assert_eq!(reply(&r, &[g]), accept(json!({ "value": g })), "{format}");
        }
        for b in bad {
            asks(&r, &[b]);
        }
    };
    fits(
        "email",
        &["a@b.co"],
        &["a", "@b.co", "a@", "a b@c.co", "a@b@c"],
    );
    fits("uri", &["https://example.com/x"], &["example.com"]);
    fits("date", &["2026-12-26"], &["26/12/2026", "2026-02-30"]);
    fits("date-time", &["2026-12-26T14:30:00Z"], &["tomorrow"]);
}

#[test]
fn a_time_without_a_zone_is_this_computers() {
    let field = json!({ "type": "string", "format": "date-time" });
    let r = one("When?", "at", field, true);
    let sent = reply(&r, &["2026-12-26 14:30"]);
    let at = sent.pointer("/content/at").unwrap().as_str().unwrap();
    let at = chrono::DateTime::parse_from_rfc3339(at).unwrap();
    assert_eq!(
        at.with_timezone(&Local).naive_local().to_string(),
        "2026-12-26 14:30:00"
    );
}

#[test]
fn a_choice_shows_its_title_and_sends_its_value() {
    let field = json!({
        "type": "string",
        "oneOf": [
            { "const": "#f00", "title": "Red" },
            { "const": "#0f0", "title": "Green" },
        ],
        "default": "#0f0",
    });
    let r = one("Which colour?", "colour", field, true);
    let q = asks(&r, &[]);
    assert_eq!(q.options, ["Red", "Green"]);
    assert_eq!(q.option_details.len(), 1);
    assert_eq!(q.option_details[0].label, "Green");
    assert!(q.option_details[0].recommended);
    for red in ["Red", "red", "#f00"] {
        assert_eq!(reply(&r, &[red]), accept(json!({ "colour": "#f00" })));
    }
    assert_eq!(
        asks(&r, &["Blue"]).question,
        "Pick from the choices. Which colour?"
    );
}

#[test]
fn older_enum_names_are_titles_and_equal_titles_are_told_apart() {
    let named = json!({ "type": "string", "enum": ["a", "b"], "enumNames": ["First", "Second"] });
    assert_eq!(
        asks(&one("Which?", "x", named, true), &[]).options,
        ["First", "Second"]
    );
    let same = json!({
        "type": "string",
        "oneOf": [{ "const": "1", "title": "Main" }, { "const": "2", "title": "Main" }],
    });
    let r = one("Which?", "x", same, true);
    assert_eq!(asks(&r, &[]).options, ["Main (1)", "Main (2)"]);
    assert_eq!(reply(&r, &["Main (2)"]), accept(json!({ "x": "2" })));
}

#[test]
fn several_choices_go_back_as_a_list_even_with_commas_in_them() {
    let field = json!({
        "type": "array",
        "minItems": 1,
        "maxItems": 2,
        "items": { "type": "string", "enum": ["Red", "Red, dark", "Green"] },
    });
    let r = one("Which colours?", "colours", field, true);
    let q = asks(&r, &[]);
    assert!(q.multi_select);
    assert_eq!(q.body.as_deref(), Some("Pick 1 to 2 choices."));
    assert_eq!(
        reply(&r, &["Red, dark, Green"]),
        accept(json!({ "colours": ["Red, dark", "Green"] }))
    );
    // Too many, a note beside the ticks, and words of the user's own.
    for wrong in ["Red, Red, dark, Green", "Red\n\nand blue", "Blue"] {
        asks(&r, &[wrong]);
    }
}

#[test]
fn a_field_the_server_can_do_without_may_be_left_blank() {
    let r = one("Any note?", "note", json!({ "type": "string" }), false);
    assert_eq!(asks(&r, &[]).options, [SKIP]);
    assert_eq!(reply(&r, &[SKIP]), accept(json!({})));
    assert_eq!(reply(&r, &["hi"]), accept(json!({ "note": "hi" })));

    // A list that has to be there may still be empty.
    let list = json!({ "type": "array", "items": { "enum": ["a"] } });
    let r = one("Which?", "tags", list, true);
    assert_eq!(reply(&r, &[SKIP]), accept(json!({ "tags": [] })));

    // One that must have a value can't be.
    let r = one(
        "Which project?",
        "project",
        json!({ "type": "integer" }),
        true,
    );
    asks(&r, &[SKIP]);
}

#[test]
fn a_default_is_offered_as_an_answer() {
    let field = json!({ "type": "string", "default": "main" });
    let r = one("Which branch?", "branch", field, true);
    let q = asks(&r, &[]);
    assert_eq!(q.options, ["main"]);
    assert!(q.option_details[0].recommended);
    assert_eq!(reply(&r, &["main"]), accept(json!({ "branch": "main" })));

    let count = one(
        "Count?",
        "n",
        json!({ "type": "integer", "default": 5 }),
        true,
    );
    assert_eq!(asks(&count, &[]).options, ["5"]);
    assert_eq!(reply(&count, &["5"]), accept(json!({ "n": 5 })));
}

#[test]
fn yes_or_no_is_a_true_or_false() {
    let r = one("Notify them?", "notify", json!({ "type": "boolean" }), true);
    assert_eq!(asks(&r, &[]).options, ["Yes", "No"]);
    assert_eq!(reply(&r, &["Yes"]), accept(json!({ "notify": true })));
    assert_eq!(reply(&r, &["no"]), accept(json!({ "notify": false })));
}

#[test]
fn a_message_with_no_form_is_a_yes_or_a_refusal() {
    let r = request(
        "Delete 3 files?",
        json!({ "type": "object", "properties": {} }),
        &[],
    );
    let q = asks(&r, &[]);
    assert_eq!(q.question, "Delete 3 files?");
    assert_eq!(q.options, ["Yes", "No"]);
    assert_eq!(q.decline, None);
    assert_eq!(reply(&r, &["Yes"]), accept(json!({})));
    assert_eq!(reply(&r, &["No"]), json!({ "action": "decline" }));
    assert_eq!(
        asks(&r, &["perhaps"]).question,
        "Pick from the choices. Delete 3 files?"
    );
}

/// Two fields, whose names sort the other way round.
fn issue() -> McpInputRequest {
    request(
        "Fill in the issue",
        json!({
            "type": "object",
            "properties": {
                "body": { "type": "string" },
                "title": { "type": "string", "title": "Title" },
            },
            "required": ["title", "body"],
        }),
        &["title", "body"],
    )
}

#[test]
fn several_fields_are_asked_in_the_servers_order_and_read_back() {
    let r = issue();
    assert_eq!(asks(&r, &[]).question, "Fill in the issue. Title:");
    assert_eq!(asks(&r, &["Crash"]).question, "Body:");
    let review = asks(&r, &["Crash", "It\ncrashes"]);
    assert_eq!(review.question, "Send this to Tracker?");
    assert_eq!(
        review.body.as_deref(),
        Some("- **Title**: Crash\n- **Body**: It crashes")
    );
    assert_eq!(review.options, [SEND, AGAIN]);
    assert_eq!(
        reply(&r, &["Crash", "It\ncrashes", SEND]),
        accept(json!({ "title": "Crash", "body": "It\ncrashes" }))
    );
}

#[test]
fn the_answers_are_read_back_as_they_were_given() {
    let shown = |answer: &str| asks(&issue(), &[answer, "x"]).body.unwrap();
    assert!(shown("a <b>*x*</b>").contains("**Title**: `a <b>*x*</b>`\n"));
    assert!(shown("`rm` it").contains("**Title**: `` `rm` it ``\n"));
    assert!(shown("me@example.com, 3 (or 4)").contains("**Title**: me@example.com, 3 (or 4)\n"));
}

#[test]
fn starting_again_forgets_the_first_answers() {
    let r = issue();
    let first = ["Crash", "It crashes", AGAIN];
    assert_eq!(asks(&r, &first).question, "Fill in the issue. Title:");
    assert_eq!(
        reply(
            &r,
            &["Crash", "It crashes", AGAIN, "Hang", "It hangs", SEND]
        ),
        accept(json!({ "title": "Hang", "body": "It hangs" }))
    );
    assert!(asks(&r, &["Crash", "It crashes", "what?"])
        .question
        .starts_with("Pick from the choices."));
}

#[test]
fn turning_it_down_anywhere_declines_the_whole_form() {
    let r = issue();
    for answers in [
        &[DECLINE][..],
        &["Crash", DECLINE],
        &["Crash", "It crashes", DECLINE],
    ] {
        assert_eq!(reply(&r, answers), json!({ "action": "decline" }));
    }
}

#[test]
fn what_is_not_a_form_is_refused_with_the_reason() {
    let other = |payload: Value| McpInputRequest {
        key: "q1".into(),
        payload,
        field_order: Vec::new(),
    };
    let sampling = other(json!({ "method": "sampling/createMessage", "params": {} }));
    assert!(step(&sampling, &[])
        .unwrap_err()
        .contains("sampling/createMessage"));
    let url = other(json!({
        "method": "elicitation/create",
        "params": { "mode": "url", "message": "Sign in", "url": "https://example.com" },
    }));
    assert!(step(&url, &[]).unwrap_err().contains("open a web page"));
    let nested = one("Where?", "place", json!({ "type": "object" }), true);
    assert!(step(&nested, &[]).unwrap_err().contains("\"place\""));
}

#[test]
fn something_that_never_answers_well_is_not_asked_for_ever() {
    let r = one("Count?", "n", json!({ "type": "integer" }), true);
    assert!(step(&r, &vec!["?"; MAX_ANSWERS - 1]).is_ok());
    assert!(step(&r, &vec!["?"; MAX_ANSWERS]).is_err());
}
