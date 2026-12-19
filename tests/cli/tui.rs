use super::*;

const TUI: &str = r#"import {panel, beside, menu, gauge, chart, wireframe, terminalInfo, openScreen, closeScreen, drawFrame, drawStyled, readEvent} from "std.tui"
"#;

#[test]
fn dashboard_prints_one_plain_frame_and_declares_vm_boundary() {
    let p = Project::new("tui-demo");
    p.write("main.jx", include_str!("../../examples/tui.jx"));
    success(p.jx(&["check", "main.jx"]));
    let output = success(p.jx(&["run", "main.jx"]));
    assert_eq!(output, success(p.jx(&["run", "main.jx", "--jit-hot=2"])));
    assert_eq!(output.lines().count(), 23);
    assert!(output.contains("RPM 3300 / line") && output.contains("3D / housing"));
    assert!(!output.contains('\x1b'));
    for row in output.lines().skip(1).take(21) {
        assert_eq!(row.len(), 80)
    }
    for backend in ["--backend=jx", "--backend=rust"] {
        failure(
            p.jx(&["build", "main.jx", backend, "-o", "app"]),
            "std.tui requires the VM",
        );
        assert!(!p.0.join("app").exists());
    }
    assert_eq!(
        success(p.run(&format!(
            "{TUI}print(terminalInfo().interactive,openScreen(true),closeScreen())"
        ))),
        "false false false\n"
    );
}

#[test]
fn widgets_align_clip_and_neutralize_control_characters() {
    let p = Project::new("tui-widgets");
    let src = r#"print(panel("热",menu(["Start","Stop","Other"],1,8),10,4,true))
print(gauge(0.5,11))
print(beside("a\n中","x",1))
print(panel("ok","x中y",4,3,false))"#;
    assert_eq!(
        success(p.run(&format!("{TUI}{src}"))),
        "+ 热 ====+\n|  Start |\n|> Stop  |\n+========+\n[##--]  50%\na  x\n中  \n+ o+\n|x |\n+--+\n"
    );
    let src = "print(menu(['A\\nB\u{1b}[2J'],0,10))";
    let output = success(p.run(&format!("{TUI}{src}")));
    assert_eq!(output, "> A B [2J \n");
}

#[test]
fn charts_handle_signed_flat_and_dense_series() {
    let p = Project::new("tui-plot");
    let src = r#"print(chart([2,0,-2],"bar",9,5))
print(chart([-1,0,1],"line",5,3))
print(chart([5,5],"line",4,3))
print(chart([1,2,1,-1,0,0,1],"bar",2,2))"#;
    assert_eq!(
        success(p.run(&format!("{TUI}{src}"))),
        "##       \n##       \n##----##-\n      ## \n      ## \n    *\n--**-\n**   \n    \n****\n    \n##\n##\n"
    );
}

#[test]
fn perspective_rotates_user_geometry_without_mutation() {
    let p = Project::new("tui-mesh");
    let src = r#"const xyz = [-1,0,0,1,0,0]
const edges = [0,1]
const front = wireframe(xyz,edges,0,0,13,7)
const side = wireframe(xyz,edges,1.57,0,13,7)
print(front)
print(side)
print(xyz,edges)"#;
    let out = success(p.run(&format!("{TUI}{src}")));
    let rows: Vec<_> = out.lines().collect();
    assert_eq!(rows[3], "o+++++++++++o");
    assert_eq!(rows[10], "      o      ");
    assert_eq!(rows[14], "[-1, 0, 0, 1, 0, 0] [0, 1]");
}

#[test]
fn malformed_views_and_closed_screens_fail_without_terminal_output() {
    let p = Project::new("tui-bounds");
    for (expr, reason) in [
        ("chart([], 'line',5,3)", "empty or oversized"),
        ("chart([0], 'pie',5,3)", "line or bar"),
        ("chart(['a'], 'bar',5,3)", "expected finite"),
        ("chart([1], 'bar',241,3)", "invalid size"),
        ("panel('a','b',4,-1,true)", "invalid size"),
        ("beside('x','y',239)", "240x100"),
        ("menu(['a'],1,8)", "invalid size"),
        ("gauge(1.01,12)", "expected ratio"),
        ("wireframe([0,1],[0,1],0,0,10,5)", "triples"),
        ("wireframe([0,0,0],[0,0],0,0,10,5)", "no extent"),
        ("wireframe([0,0,0,1,1,1],[0,2],0,0,10,5)", "edge index"),
        ("wireframe([0],[],0,0,10)", "six arguments"),
        ("readEvent(-1)", "0..60000"),
        ("readEvent(0)", "screen is not open"),
        ("drawFrame('text')", "screen is not open"),
        ("drawStyled('text',[17])", "row color"),
    ] {
        let output = p.run(&format!("{TUI}{expr}"));
        assert!(output.stdout.is_empty());
        failure(output, reason);
    }
}

#[test]
fn pseudo_terminal_handles_split_input_mouse_resize_and_cleanup() {
    let result = Command::new("/usr/bin/python3")
        .args(["-I", "-B", "tools/tui_probe.py", JX])
        .output()
        .unwrap();
    let out = success(result);
    assert!(out.contains("13 / 0 / 7") && out.contains("normal and error recovery OK"));
}
