//! Commands run for an agent (#205): with a `vfs::PathScope` active, every command that reads,
//! writes or deletes a file it was given a path for stays inside the scope's folders.

use solidcraft_derive::json;
use solidcraft_io::vfs::{PathScope, scoped};

use crate::*;

#[test]
fn file_commands_stay_inside_the_agents_folders() {
    let base = solidcraft_io::vfs::temp_dir().join(format!("solidcraft-path-scope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, out) = (base.join("root"), base.join("out"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let at = |d: &std::path::Path, f: &str| d.join(f).to_string_lossy().to_string();
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10})).unwrap();
    std::fs::write(out.join("part.solidcraft"), solidcraft_io::write_design(&s.doc).unwrap()).unwrap();
    std::fs::write(out.join("p.csv"), "name,expression\nw,5 mm\n").unwrap();

    scoped(Some(PathScope::new([root.clone()])), || {
        // Inside: the usual workflow.
        s.execute("file.save_as", &json!({"path": at(&root, "part.solidcraft")})).unwrap();
        s.execute("file.export", &json!({"path": at(&root, "part.step")})).unwrap();
        s.execute("doc.open", &json!({"path": at(&root, "part.solidcraft")})).unwrap();
        // Outside, directly or through `..`: refused, with the reason.
        for (cmd, p) in [
            ("file.save_as", json!({"path": at(&out, "x.solidcraft")})),
            ("file.save", json!({"path": at(&root, "../out/x.solidcraft")})),
            ("file.export", json!({"path": at(&out, "x.stl")})),
            ("file.export_view_dxf", json!({"path": at(&out, "x.dxf"),"camera":solidcraft_viewport::Camera::default()})),
            ("file.export", json!({"path": at(&out, "x.json"), "format": "json"})),
            ("file.save_as", json!({"path": at(&out, "x.json"), "format": "json", "preview": true})),
            ("parameters.export", json!({"path": at(&out, "x.csv")})),
            ("doc.open", json!({"path": at(&out, "part.solidcraft")})),
            ("parameters.import", json!({"path": at(&out, "p.csv")})),
            ("sketch.insert_dxf", json!({"path": at(&out, "a.dxf")})),
            ("doc.recovery_list", json!({"dir": out.to_string_lossy()})),
            ("doc.recovery_discard", json!({"dir": out.to_string_lossy(), "id": "part"})),
            ("doc.recover", json!({"dir": out.to_string_lossy(), "id": "part", "discard": true})),
        ] {
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains("outside the folders this agent may use"), "{cmd}: {e}");
        }
        // A font file named by path is a file read too; the built-in font still works.
        s.execute("sketch.create", &json!({"plane": "XY"})).unwrap();
        let e = s.execute("sketch.text", &json!({"text": "A", "at": [0, 0], "font": at(&out, "f.ttf")})).unwrap_err().to_string();
        assert!(e.contains("outside the folders this agent may use"), "sketch.text: {e}");
        s.execute("sketch.text", &json!({"text": "A", "at": [0, 0]})).unwrap();
        s.execute("sketch.finish", &json!({})).unwrap();
        // Saving follows a link to its file (#845), so a link that leads out is refused.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(out.join("part.solidcraft"), root.join("linked.solidcraft")).unwrap();
            let e = s.execute("file.save_as", &json!({"path": at(&root, "linked.solidcraft")})).unwrap_err().to_string();
            assert!(e.contains("outside the folders this agent may use"), "save through a link: {e}");
        }
        // The default recovery folder isn't one of the agent's folders either.
        assert!(s.execute("doc.recovery_list", &json!({})).is_err());
    });
    let left: Vec<_> = std::fs::read_dir(&out).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 2, "nothing written or deleted outside: {left:?}");
    // Without a scope (the user's own dialogs) nothing changes.
    s.execute("file.export", &json!({"path": at(&out, "x.stl")})).unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

/// A save or an export into `root/a/b/file` creates `a` and `b` when `root` is an explicit
/// allow-path folder. The same path outside the root, through `..`, through a link, or only in a
/// design folder creates nothing. `file.new_folder` follows the same rule, and with no scope it
/// creates the folder it was given.
#[test]
fn missing_parents_are_created_for_a_save_or_export_inside_an_explicit_root() {
    let base = solidcraft_io::vfs::temp_dir().join(format!("solidcraft-path-scope-parents-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, out, design) = (base.join("root"), base.join("out"), base.join("design"));
    for dir in [&root, &out, &design] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let at = |d: &std::path::Path, f: &str| d.join(f).to_string_lossy().into_owned();
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10})).unwrap();

    // No scope: a missing folder is still an error, and nothing is created.
    assert!(s.execute("file.save_as", &json!({"path": at(&root, "missing/part.sc")})).is_err());
    assert!(!root.join("missing").exists());

    scoped(Some(PathScope::new([root.clone()])), || {
        s.execute("file.save_as", &json!({"path": at(&root, "a/b/part.sc")})).unwrap();
        assert!(root.join("a/b").is_dir());
        assert!(root.join("a/b/part.sc").is_file());
        s.execute("file.save", &json!({"path": at(&root, "a/b/c/other.sc")})).unwrap();
        assert!(root.join("a/b/c/other.sc").is_file());
        s.execute("file.export", &json!({"path": at(&root, "c/d/part.stl"), "format": "stl"})).unwrap();
        assert!(root.join("c/d").is_dir());
        assert!(root.join("c/d/part.stl").is_file());

        let made = s.execute("file.new_folder", &json!({"path": at(&root, "e/f")})).unwrap();
        assert_eq!(made["created"], json!(true));
        assert!(root.join("e/f").is_dir());
        let again = s.execute("file.new_folder", &json!({"path": at(&root, "e/f")})).unwrap();
        assert_eq!(again["created"], json!(false));

        for (cmd, path) in [
            ("file.save_as", at(&out, "n/x.sc")),
            ("file.export", at(&out, "n/x.stl")),
            ("file.new_folder", at(&out, "n/made")),
            ("file.save_as", at(&root, "missing/../../out/x.sc")),
            ("file.new_folder", at(&root, "missing/../../out/made")),
        ] {
            let err = s.execute(cmd, &json!({"path": path})).unwrap_err().to_string();
            assert!(err.contains("outside the folders") || err.contains("its folder does not exist"), "{cmd}: {err}");
        }
        assert!(!out.join("n").exists());
        assert!(!out.join("x.sc").exists() && !out.join("made").exists());
        assert!(!root.join("missing").exists());

        std::fs::write(root.join("e/file"), b"x").unwrap();
        let err = s.execute("file.new_folder", &json!({"path": at(&root, "e/file")})).unwrap_err().to_string();
        assert!(err.contains("not a directory"), "{err}");
        assert!(root.join("e/file").is_file());
    });

    let design_scope = PathScope::new([]).with_design_folder(&design);
    assert!(design_scope.roots().is_empty() && !design_scope.design_roots().is_empty(), "{design_scope:?}");
    scoped(Some(design_scope), || {
        let err = s.execute("file.save_as", &json!({"path": at(&design, "sub/part.sc")})).unwrap_err().to_string();
        assert!(err.contains("its folder does not exist"), "{err}");
        assert!(s.execute("file.new_folder", &json!({"path": at(&design, "made")})).is_err());
        assert!(s.execute("file.export", &json!({"path": at(&design, "sub/part.stl")})).is_err());
    });
    assert!(!design.join("sub").exists() && !design.join("made").exists());

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&out, root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("absent"), root.join("dangling")).unwrap();
        scoped(Some(PathScope::new([root.clone()])), || {
            for (cmd, path) in [
                ("file.save_as", at(&root, "link/sub/x.sc")),
                ("file.export", at(&root, "link/sub/x.stl")),
                ("file.new_folder", at(&root, "link/made")),
                ("file.new_folder", at(&root, "dangling/sub")),
                ("file.save_as", at(&root, "dangling/sub/x.sc")),
            ] {
                let err = s.execute(cmd, &json!({"path": path})).unwrap_err().to_string();
                assert!(err.contains("outside the folders this agent may use"), "{cmd}: {err}");
            }
        });
        assert!(!out.join("sub").exists() && !out.join("made").exists());
        assert!(!root.join("absent").exists());
        assert!(std::fs::symlink_metadata(root.join("dangling")).unwrap().file_type().is_symlink());
    }

    assert!(solidcraft_io::vfs::current_scope().is_none());
    let plain = s.execute("file.new_folder", &json!({"path": at(&base, "plain/nested")})).unwrap();
    assert_eq!(plain["created"], json!(true));
    assert!(base.join("plain/nested").is_dir());
    let plain = s.execute("file.new_folder", &json!({"path": at(&base, "plain/nested")})).unwrap();
    assert_eq!(plain["created"], json!(false));
    let _ = std::fs::remove_dir_all(&base);
}

/// A design names the font file of its text, and opening it reads that file: for an agent, a
/// font outside its folders stays unread, even one already read (and cached) for the user.
#[test]
fn a_designs_font_file_stays_inside_the_agents_folders() {
    let base = solidcraft_io::vfs::temp_dir().join(format!("solidcraft-font-scope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, out) = (base.join("root"), base.join("out"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let font = out.join("f.ttf");
    std::fs::write(&font, solidcraft_sketch::font_data(None).unwrap().bytes()).unwrap();
    let mut s = Session::default();
    s.execute("sketch.create", &json!({"plane": "XY"})).unwrap();
    s.execute("sketch.text", &json!({"text": "A", "at": [0, 0], "font": font.to_string_lossy()})).unwrap();
    s.execute("sketch.finish", &json!({})).unwrap();
    let design = root.join("text.solidcraft");
    std::fs::write(&design, solidcraft_io::write_design(&s.doc).unwrap()).unwrap();
    let open = json!({"path": design.to_string_lossy()});
    // The sketch's warning says what its text couldn't read.
    let warnings = |s: &Session| s.model.results.iter().filter_map(|r| r.warning.clone()).collect::<Vec<_>>().join("; ");
    s.execute("doc.open", &open).unwrap();
    assert!(warnings(&s).is_empty(), "the user's own open reads it: {}", warnings(&s));
    scoped(Some(PathScope::new([root.clone()])), || {
        s.execute("doc.open", &open).unwrap();
        assert!(warnings(&s).contains("outside the folders this agent may use"), "{}", warnings(&s));
    });
    let _ = std::fs::remove_dir_all(&base);
}

/// `file.move`, `file.rename`, and `file.trash` stay inside an agent's allowed folders. A refused
/// call creates nothing and deletes nothing. With no scope, trash of anything that is not a design
/// file is refused rather than deleted.
#[test]
fn move_rename_and_trash_stay_inside_the_agents_folders() {
    let base = solidcraft_io::vfs::temp_dir().join(format!("solidcraft-path-scope-move-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, out) = (base.join("root"), base.join("out"));
    std::fs::create_dir_all(root.join("Parts/sub")).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let at = |d: &std::path::Path, f: &str| d.join(f).to_string_lossy().into_owned();
    std::fs::write(root.join("Parts/sub/part.sc"), b"part-bytes").unwrap();
    std::fs::write(root.join("note.txt"), b"note").unwrap();
    let part = at(&root, "Parts/sub/part.sc");
    let note = at(&root, "note.txt");
    let mut s = Session { path: Some(part.clone()), ..Default::default() };

    let err = s.execute("file.trash", &json!({"path": &note})).unwrap_err().to_string();
    assert!(err.contains("trash needs an allowed folder, start with --allow-path"), "{err}");
    assert_eq!(std::fs::read(&note).unwrap(), b"note");
    let err = s.execute("file.trash", &json!({"path": at(&root, "Parts")})).unwrap_err().to_string();
    assert!(err.contains("trash needs an allowed folder, start with --allow-path"), "{err}");
    assert!(root.join("Parts").is_dir());
    assert!(s.execute("file.move", &json!({"from": &note, "to": at(&root, "missing/note.txt")})).is_err());
    assert!(!root.join("missing").exists());
    assert_eq!(std::fs::read(&note).unwrap(), b"note");
    let both = s
        .execute("file.move", &json!({"from": &note, "to": at(&root, "x.txt"), "path": &note, "destination": at(&root, "y.txt")}))
        .unwrap_err()
        .to_string();
    assert!(both.contains("not both"), "{both}");
    assert!(!root.join("x.txt").exists() && !root.join("y.txt").exists());

    scoped(Some(PathScope::new([root.clone()])), || {
        let moved = s.execute("file.move", &json!({"from": &note, "to": at(&root, "notes/note.txt")})).unwrap();
        assert_eq!(moved["from"], json!(note));
        assert_eq!(moved["to"], json!(at(&root, "notes/note.txt")));
        assert_eq!(moved["path"], json!(note));
        assert_eq!(moved["destination"], json!(at(&root, "notes/note.txt")));
        assert_eq!(std::fs::read(root.join("notes/note.txt")).unwrap(), b"note");
        s.execute("file.move", &json!({"from": at(&root, "notes/note.txt"), "to": &note})).unwrap();

        let renamed = s.execute("file.rename", &json!({"path": &part, "name": "renamed.sc"})).unwrap();
        let renamed_to = at(&root, "Parts/sub/renamed.sc");
        assert_eq!(renamed["from"], json!(part));
        assert_eq!(renamed["to"], json!(renamed_to));
        assert_eq!(s.path.as_deref(), Some(renamed_to.as_str()));
        assert_eq!(std::fs::read(&renamed_to).unwrap(), b"part-bytes");
        let slash = s.execute("file.rename", &json!({"path": &renamed_to, "name": "a/b"})).unwrap_err().to_string();
        assert!(slash.contains("no /") || slash.contains("same folder"), "{slash}");
        assert!(root.join("Parts/sub/renamed.sc").is_file());
        s.execute("file.rename", &json!({"path": &renamed_to, "name": "part.sc"})).unwrap();
        assert_eq!(s.path.as_deref(), Some(part.as_str()));

        let archive = at(&root, "Archive");
        s.execute("file.move", &json!({"from": at(&root, "Parts"), "to": &archive})).unwrap();
        assert_eq!(s.path.as_deref(), Some(at(&root, "Archive/sub/part.sc").as_str()));
        assert_eq!(std::fs::read(root.join("Archive/sub/part.sc")).unwrap(), b"part-bytes");
        s.execute("file.move", &json!({"from": &archive, "to": at(&root, "Parts")})).unwrap();
        assert_eq!(s.path.as_deref(), Some(part.as_str()));

        let escaped = at(&root, "../out/escaped.txt");
        let err = s.execute("file.move", &json!({"from": &note, "to": &escaped})).unwrap_err().to_string();
        assert!(err.contains(".."), "{err}");
        assert!(!out.join("escaped.txt").exists());
        assert_eq!(std::fs::read(&note).unwrap(), b"note");
        std::fs::write(out.join("outside.txt"), b"out").unwrap();
        let err = s.execute("file.move", &json!({"from": at(&out, "outside.txt"), "to": at(&root, "outside.txt")})).unwrap_err().to_string();
        assert!(err.contains("outside"), "{err}");
        assert_eq!(std::fs::read(out.join("outside.txt")).unwrap(), b"out");
        assert!(!root.join("outside.txt").exists());

        std::fs::write(root.join("kept.txt"), b"kept").unwrap();
        let err = s.execute("file.move", &json!({"from": &note, "to": at(&root, "kept.txt")})).unwrap_err().to_string();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(std::fs::read(&note).unwrap(), b"note");
        assert_eq!(std::fs::read(root.join("kept.txt")).unwrap(), b"kept");

        let err = s.execute("file.move", &json!({"from": at(&root, "Parts"), "to": at(&root, "Parts/nested")})).unwrap_err().to_string();
        assert!(err.contains("into itself"), "{err}");
        assert!(!root.join("Parts/nested").exists());
        let err = s.execute("file.move", &json!({"from": root.to_string_lossy(), "to": at(&root, "renamed-root")})).unwrap_err().to_string();
        assert!(err.contains("cannot move an allowed folder"), "{err}");
        let err = s.execute("file.move", &json!({"from": &note, "to": at(&root, ".trash/note.txt")})).unwrap_err().to_string();
        assert!(err.contains("trash folder"), "{err}");
        assert!(!root.join(".trash").exists(), "a refused move does not create .trash");

        // The design this session has open is not trashed, and the session path does not follow
        // a file into the trash.
        let err = s.execute("file.trash", &json!({"path": &part})).unwrap_err().to_string();
        assert!(err.contains("design is open; close or save elsewhere first"), "{err}");
        assert_eq!(s.path.as_deref(), Some(part.as_str()));
        assert_eq!(std::fs::read(&part).unwrap(), b"part-bytes");
        assert!(!root.join(".trash").exists(), "a refused trash does not create .trash");

        // Detach the session, then the trash mechanics (collision suffix, restore by moving) still run.
        s.path = None;
        let trashed = s.execute("file.trash", &json!({"path": &part})).unwrap();
        let trashed_to = trashed["to"].as_str().unwrap().to_string();
        assert!(trashed_to.ends_with(".trash/Parts/sub/part.sc"), "{trashed_to}");
        assert_eq!(trashed["from"], json!(part));
        assert_eq!(trashed["trashed"], json!(true));
        assert_eq!(std::fs::read(&trashed_to).unwrap(), b"part-bytes");
        assert!(s.path.is_none());
        std::fs::write(&part, b"again").unwrap();
        let second = s.execute("file.trash", &json!({"path": &part})).unwrap();
        let second_to = second["to"].as_str().unwrap().to_string();
        assert!(second_to.contains(".deleted-") && second_to.ends_with(".sc"), "{second_to}");
        assert_eq!(std::fs::read(&trashed_to).unwrap(), b"part-bytes");
        assert_eq!(std::fs::read(&second_to).unwrap(), b"again");
        let err = s.execute("file.trash", &json!({"path": &trashed_to})).unwrap_err().to_string();
        assert!(err.contains("already in the trash"), "{err}");
        assert_eq!(std::fs::read(&trashed_to).unwrap(), b"part-bytes");
        let err = s.execute("file.trash", &json!({"path": at(&root, ".trash")})).unwrap_err().to_string();
        assert!(err.contains("trash"), "{err}");

        let restored = at(&root, "Parts/sub/restored.sc");
        s.execute("file.move", &json!({"from": &trashed_to, "to": &restored})).unwrap();
        assert_eq!(std::fs::read(&restored).unwrap(), b"part-bytes");
        assert!(!std::path::Path::new(&trashed_to).exists());
        assert!(s.path.is_none(), "moving a file this session is not open on leaves the session path");
    });

    let hidden = PathScope::new([root.clone()]).without_hidden();
    std::fs::write(root.join(".secret"), b"secret").unwrap();
    std::fs::create_dir_all(root.join(".trash")).unwrap();
    std::fs::write(root.join(".trash/hidden.sc"), b"hidden-bytes").unwrap();
    scoped(Some(hidden), || {
        let err = s.execute("file.move", &json!({"from": at(&root, ".secret"), "to": at(&root, "secret.txt")})).unwrap_err().to_string();
        assert!(err.contains("outside") || err.contains("hidden"), "{err}");
        assert_eq!(std::fs::read(root.join(".secret")).unwrap(), b"secret");
        s.execute("file.move", &json!({"from": at(&root, ".trash/hidden.sc"), "to": at(&root, "hidden-restored.sc")})).unwrap();
        assert_eq!(std::fs::read(root.join("hidden-restored.sc")).unwrap(), b"hidden-bytes");
    });

    #[cfg(unix)]
    {
        std::fs::write(root.join("target.sc"), b"target").unwrap();
        std::os::unix::fs::symlink("target.sc", root.join("link.sc")).unwrap();
        std::os::unix::fs::symlink(&out, root.join("escape")).unwrap();
        std::os::unix::fs::symlink(root.join("missing-target"), root.join("dangling")).unwrap();
        scoped(Some(PathScope::new([root.clone()])), || {
            let err = s.execute("file.move", &json!({"from": at(&root, "link.sc"), "to": at(&root, "moved-link.sc")})).unwrap_err().to_string();
            assert!(err.contains("symbolic link"), "{err}");
            assert_eq!(std::fs::read(root.join("target.sc")).unwrap(), b"target");
            let err = s.execute("file.move", &json!({"from": &note, "to": at(&root, "dangling")})).unwrap_err().to_string();
            assert!(err.contains("already exists"), "{err}");
            assert_eq!(std::fs::read(&note).unwrap(), b"note");
            let err = s.execute("file.move", &json!({"from": &note, "to": at(&root, "escape/out.txt")})).unwrap_err().to_string();
            assert!(err.contains("symbolic link") || err.contains("outside"), "{err}");
            assert!(!out.join("out.txt").exists());
        });
    }

    let design = PathScope::new([]).with_design_folder(&root);
    scoped(Some(design), || {
        let err = s.execute("file.move", &json!({"from": &note, "to": at(&root, "only-design/note.txt")})).unwrap_err().to_string();
        assert!(err.contains("outside") || err.contains("folder does not exist"), "{err}");
        assert!(!root.join("only-design").exists());
        let err = s.execute("file.trash", &json!({"path": &note})).unwrap_err().to_string();
        assert!(err.contains("outside") || err.contains("allow-path") || err.contains("allowed folder"), "{err}");
    });
    assert_eq!(std::fs::read(&note).unwrap(), b"note");
    assert!(solidcraft_io::vfs::current_scope().is_none());
    let _ = std::fs::remove_dir_all(&base);
}

/// An agent's session is one design. The design that is open is never moved into the trash, nor
/// the folder that holds it. Renaming or moving it renames the design when its name came from the
/// file; a name the user chose stays.
#[test]
fn an_agent_session_keeps_its_open_design() {
    let base = solidcraft_io::vfs::temp_dir().join(format!("solidcraft-path-scope-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("root");
    std::fs::create_dir_all(root.join("Parts/sub")).unwrap();
    let at = |f: &str| root.join(f).to_string_lossy().into_owned();
    let (part, note) = (at("Parts/sub/part.sc"), at("note.txt"));
    std::fs::write(&part, b"part-bytes").unwrap();
    std::fs::write(&note, b"note").unwrap();
    let mut s = Session::new(solidcraft_doc::Document::new("part"));
    s.path = Some(part.clone());

    scoped(Some(PathScope::new([root.clone()])), || {
        // (a) The open design, and the folders that hold it, cannot be trashed.
        for target in [part.clone(), at("Parts/sub"), at("Parts")] {
            let err = s.execute("file.trash", &json!({"path": &target})).unwrap_err().to_string();
            assert!(err.contains("design is open; close or save elsewhere first"), "{target}: {err}");
            assert!(std::path::Path::new(&part).is_file(), "the open design stays");
            assert!(!root.join(".trash").exists(), "nothing is created in the trash");
            assert_eq!(s.path.as_deref(), Some(part.as_str()));
        }
        // Something else still can be.
        let trashed = s.execute("file.trash", &json!({"path": &note})).unwrap();
        assert_eq!(trashed["to"], json!(at(".trash/note.txt")));
        s.execute("file.move", &json!({"from": at(".trash/note.txt"), "to": &note})).unwrap();

        // (b) A name that came from the file follows a rename and a move of the folder holding it.
        let renamed = s.execute("file.rename", &json!({"path": &part, "name": "renamed.sc"})).unwrap();
        let renamed_to = at("Parts/sub/renamed.sc");
        assert_eq!(renamed["to"], json!(renamed_to));
        assert_eq!(s.path.as_deref(), Some(renamed_to.as_str()));
        assert_eq!(s.doc.name, "renamed");
        s.execute("file.move", &json!({"from": at("Parts"), "to": at("Archive")})).unwrap();
        assert_eq!(s.path.as_deref(), Some(at("Archive/sub/renamed.sc").as_str()));
        assert_eq!(s.doc.name, "renamed");
        s.execute("file.move", &json!({"from": at("Archive/sub/renamed.sc"), "to": at("Archive/sub/final.sc")})).unwrap();
        assert_eq!((s.doc.name.as_str(), s.path.as_deref()), ("final", Some(at("Archive/sub/final.sc").as_str())));
        // A name the user chose is kept.
        s.user_named = true;
        s.doc_mut().name = "My Part".into();
        s.execute("file.rename", &json!({"path": at("Archive/sub/final.sc"), "name": "again.sc"})).unwrap();
        assert_eq!(s.doc.name, "My Part");
        assert_eq!(s.path.as_deref(), Some(at("Archive/sub/again.sc").as_str()));
    });
    let _ = std::fs::remove_dir_all(&base);
}

/// Replacing the design open in an agent's session needs `discard_unsaved: true` while that
/// design has unsaved changes. The error names the unsaved design. The desktop window has no
/// scope and is not refused.
#[test]
fn an_agent_session_refuses_to_replace_unsaved_work() {
    let base = solidcraft_io::vfs::temp_dir().join(format!("solidcraft-path-scope-unsaved-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("root");
    std::fs::create_dir_all(&root).unwrap();
    let at = |f: &str| root.join(f).to_string_lossy().into_owned();
    let again = at("again.sc");
    std::fs::write(&again, b"part-bytes").unwrap();
    let design = solidcraft_io::write_design(&solidcraft_doc::Document::new("Other")).unwrap();
    std::fs::write(at("other.sc"), &design).unwrap();
    let mut s = Session::new(solidcraft_doc::Document::new("again"));
    s.path = Some(again.clone());

    scoped(Some(PathScope::new([root.clone()])), || {
        s.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10})).unwrap();
        assert!(s.is_dirty());
        let before = s.doc.features.len();
        for (command, params) in [
            ("file.new", json!({})),
            ("doc.open", json!({"path": at("other.sc")})),
            ("doc.open", json!({"path": at("other.sc"), "discard_unsaved": false})),
            ("doc.recover", json!({"id": "missing"})),
        ] {
            let err = s.execute(command, &params).unwrap_err().to_string();
            assert!(err.contains("unsaved changes") && err.contains(&again) && err.contains("discard_unsaved"), "{command}: {err}");
            assert_eq!(s.doc.features.len(), before, "{command} left the design alone");
            assert_eq!(s.path.as_deref(), Some(again.as_str()));
        }
        // An unsaved design with no file is named instead.
        let mut fresh = Session::new(solidcraft_doc::Document::new("Sketchpad"));
        fresh.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10})).unwrap();
        let err = fresh.execute("file.new", &json!({})).unwrap_err().to_string();
        assert!(err.contains("Sketchpad") && err.contains("not saved to a file yet"), "{err}");
        // Saving it lifts the guard; so does an explicit discard.
        s.execute("file.save", &json!({})).unwrap();
        assert!(!s.is_dirty());
        s.execute("doc.open", &json!({"path": at("other.sc")})).unwrap();
        assert_eq!(s.doc.name, "Other");
        s.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10})).unwrap();
        s.execute("file.new", &json!({"discard_unsaved": true})).unwrap();
        assert!(s.doc.features.is_empty());
        fresh.execute("doc.open", &json!({"path": at("other.sc"), "discard_unsaved": true})).unwrap();
        assert_eq!(fresh.doc.name, "Other");
    });

    // Without a scope (the desktop window, which asks the person) nothing is refused.
    let mut loose = Session::default();
    loose.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10})).unwrap();
    loose.execute("file.new", &json!({})).unwrap();
    assert!(loose.doc.features.is_empty());
    let _ = std::fs::remove_dir_all(&base);
}
