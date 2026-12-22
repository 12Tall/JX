use super::*;

const TUI: &str = r#"import {panel, beside, menu, gauge, chart, wireframe, terminalInfo, openScreen, closeScreen, drawFrame, drawStyled, readEvent} from "std.tui"
"#;

#[test]
fn redirected_dashboard_prints_one_plain_frame() {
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
    failure(
        p.jx(&["build", "main.jx", "--backend=rust", "-o", "app"]),
        "std.tui requires the VM",
    );
    assert!(!p.0.join("app").exists());
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(p.jx(&["build", "main.jx", "-o", "app"]));
        fs::remove_file(p.0.join("main.jx")).unwrap();
        assert_eq!(success(p.app()), output);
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
    let src = "import {menu} from 'std.tui'\nprint(menu(['A\\nB\u{1b}[2J'],0,10))";
    let output = success(p.run(src));
    assert_eq!(output, "> A B [2J \n");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(machine::compile(&p));
        assert_eq!(success(p.app()), output);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn standalone_widgets_match_vm_without_source_or_terminal() {
    let p = Project::new("tui-standalone");
    let source = r#"import {panel as frame, beside as pair, menu as pick, gauge as meter, chart as graph, wireframe as mesh} from "std.tui"
const items = ["A\tB","启🙂动"]
print(frame("热",pair(pick(items,1,8),meter(0.5,10),1),21,4,true))
const data = [-2,0.0,2]
print(frame("plot",pair(graph(data,"line",5,3),graph(data,"bar",6,3),1),14,5,false))
const xyz = [-1,0.0,0,1,0,0,0,1,1.0]
const edges = [0,1,1,2,2,0]
const front = mesh(xyz,edges,0,0,9,5)
const tilted = mesh(xyz,edges,1.1,0.5,9,5)
print(frame("3D",pair(front,tilted,1),21,7,false))
print(data,xyz,edges)
try { frame("a","b",4,-1,true) } catch(e) { print(e) }
try { pair("x","y",239) } catch(e) { print(e) }
try { pick(items,2,8) } catch(e) { print(e) }
try { meter(1.01,12) } catch(e) { print(e) }
try { graph([0.0/0.0],"line",5,3) } catch(e) { print(e) }
try { mesh(xyz,[0,3],0,0,9,5) } catch(e) { print(e) }
print(meter(1,8))
"#;
    let expected = success(p.run(source));
    assert!(
        expected
            .starts_with("+ 热 ===============+\n|  A B    [##-]  50%|\n|> 启🙂动           |\n")
    );
    assert!(!expected.contains(['\x1b', '\t']));
    assert!(expected.contains("| o.....o   o#      |"));
    assert!(expected.ends_with(concat!(
        "[-2, 0, 2] [-1, 0, 0, 1, 0, 0, 0, 1, 1] [0, 1, 1, 2, 2, 0]\n",
        "panel: invalid size or index\n",
        "beside: layout exceeds 240x100 cells\n",
        "menu: invalid size or index\n",
        "gauge: expected ratio in 0..1\n",
        "chart: expected finite i32 or f64\n",
        "wireframe: edge index outside model\n",
        "[#] 100%\n",
    )));
    failure(
        p.jx(&["build", "main.jx", "--backend=rust", "-o", "app"]),
        "std.tui requires the VM",
    );
    assert!(!p.0.join("app").exists());
    success(p.jx(&["build", "main.jx", "-o", "app"]));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    assert_eq!(success(p.app()), expected);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn redirected_screen_validates_arguments_and_stays_closed() {
    let p = Project::new("tui-redirected");
    let source = r#"import {terminalInfo as info,openScreen as open,closeScreen as close,drawFrame as draw,drawStyled as styled,readEvent as read} from "std.tui"
const t = info()
print(t.interactive,t.cols,t.rows,t.color)
print(close(),open(true),open(false),close(),close())
try { draw("x") } catch(e) { print(e) }
try { styled("x",[16]) } catch(e) { print(e) }
try { styled("x",[17]) } catch(e) { print(e) }
try { styled("x",[1.5]) } catch(e) { print(e) }
try { styled("x",true) } catch(e) { print(e) }
const colors:i32[] = []
for i in 0..101 { colors.push(1) }
try { styled("x",colors) } catch(e) { print(e) }
try { read(-1) } catch(e) { print(e) }
try { read(60001) } catch(e) { print(e) }
try { read(0) } catch(e) { print(e) }
try { read(60000) } catch(e) { print(e) }
print(close(),info().interactive)
"#;
    let expected = concat!(
        "false 80 24 false\nfalse false false false false\n",
        "drawFrame: screen is not open\n",
        "drawStyled: screen is not open\n",
        "drawStyled: expected row color in 0..16\n",
        "drawStyled: expected row color in 0..16\n",
        "drawStyled: expected row colors\n",
        "drawStyled: too many row colors\n",
        "readEvent: timeout must be 0..60000 ms\n",
        "readEvent: timeout must be 0..60000 ms\n",
        "readEvent: screen is not open\n",
        "readEvent: screen is not open\nfalse false\n",
    );
    assert_eq!(success(p.run(source)), expected);
    success(machine::compile(&p));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    assert_eq!(success(p.app()), expected);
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
        .args(["-I", "-B", "tools/tui_probe.py", JX, "--extended"])
        .output()
        .unwrap();
    let out = success(result);
    assert!(out.contains("VM terminal checks passed"));
    assert!(out.contains("Standalone ELF terminal checks passed"));
    for message in [
        "13 / 0 / 7",
        "normal and error recovery OK",
        "102 incremental frames match full redraws",
    ] {
        assert_eq!(out.matches(message).count(), 2, "{out}");
    }
    assert!(out.contains("40 independent 3D vertex projections match"));
}
