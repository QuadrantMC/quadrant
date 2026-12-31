use super::*;

#[test]
fn the_game_and_its_commands_know_the_instance() {
    let mut given = Given::new(&[modern()]);
    given.options.jvm_args = vec!["-Dname=$INST_NAME".to_string(), "-Da=1".to_string()];
    given.options.game_args = vec!["--id=${INST_ID}".to_string(), "$PATH".to_string()];
    given.options.wrapper = ["run", "$INST_JAVA_ARGS", "$MINE"].map(String::from).into();
    given.options.env = vec![
        EnvVar {
            name: "MINE".into(),
            value: "own".into(),
        },
        EnvVar {
            name: "INST_ID".into(),
            value: "another".into(),
        },
    ];
    given.recording = Some(Recording {
        path: "/my games/run/recordings/now.jfr".into(),
    });
    let command = given.start(Player::Online(&session())).unwrap();
    let memory = "-Xmx2048M -Dname=My game -Da=1";
    assert_eq!(command.arguments[..3], [memory, "own", "/java/bin/java"]);
    let has = |wanted: &str| command.arguments.iter().any(|argument| argument == wanted);
    assert!(
        has("-Dname=My game")
            && has("--id=a")
            && has("$PATH")
            && has(&given.recording.unwrap().argument())
    );
    let known: Vec<_> = command
        .variables
        .all()
        .iter()
        .map(|variable| (variable.name.as_str(), variable.value.as_str()))
        .collect();
    assert_eq!(
        known,
        [
            ("INST_NAME", "My game"),
            ("INST_ID", "a"),
            ("INST_DIR", "/my games"),
            ("INST_MC_DIR", "/my games/a"),
            ("INST_JAVA", "/java/bin/java"),
            ("INST_JAVA_ARGS", memory),
        ]
    );
    let of_game = |name: &str| {
        let mut set = command.env.iter().filter(|variable| variable.name == name);
        (
            set.next().map(|variable| variable.value.as_str()),
            set.count(),
        )
    };
    assert_eq!(of_game("INST_NAME"), (Some("My game"), 0));
    assert_eq!(of_game("INST_ID"), (Some("another"), 0));
    assert!(
        command
            .env
            .iter()
            .all(|variable| !variable.value.contains(TOKEN))
    );
}
