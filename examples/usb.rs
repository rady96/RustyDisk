//! Makes a bootable USB on a virtual disk, for the tests that start the result. Answers are the form's, by number:
//! usb loop0 debian.iso "0=Linux that" 2=2
use rustydisk::{
    disk::{name, snapshot},
    maker::{Field, decide, look, questions},
    ops::{Op, Queue, Step},
};

fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let disks = snapshot().map_err(|e| e.to_string())?;
    let d = disks.iter().find(|d| name(d.index) == a[0]).ok_or("no such disk")?;
    let made_for_tests = a[0].starts_with("loop") || ["QEMU", "Virtual Disk"].iter().any(|m| d.model.contains(m));
    assert!(made_for_tests && !d.system, "refusing to touch {d:?}");
    let op = if a[1] == "prove" {
        Op::Prove
    } else {
        let iso = look(a[1].as_ref())?;
        println!("{iso:?}");
        let mut answers: Vec<String> = questions(&iso)?.into_iter().enumerate().map(|(n, f)| {
            let want = a[2..].iter().find_map(|s| s.strip_prefix(&format!("{n}=")));
            match f {
                Field::Text(_, v) => want.map_or(v, String::from),
                Field::Choice(q, all, i) => match want {
                    Some(w) => all.iter().find(|o| o.starts_with(w)).unwrap_or_else(|| panic!("{q}: {all:?}")).clone(),
                    None => all[i].clone(),
                },
                Field::Check(_, on) => want.map_or(if on { "1" } else { "" }, |w| w).to_string(),
            }
        }).collect();
        answers.iter_mut().for_each(|v| *v = v.trim().into());
        println!("{answers:?}");
        let letter = ('D'..='Z').rev().find(|c| cfg!(windows) && !std::path::Path::new(&format!("{c}:\\")).exists());
        decide(std::path::absolute(&a[1]).unwrap(), &iso, &answers, letter)?
    };
    let mut q = Queue::default();
    q.add(&disks, Step { disk: d.index, op })?;
    println!("{}", q.list().join("\n"));
    let (start, mut shown) = (std::time::Instant::now(), 0);
    q.apply(&mut |_, done, total| {
        let part = done * 10 / total.max(1);
        if part != shown {
            shown = part;
            println!("{}0% after {:.0?}", part, start.elapsed());
        }
        true
    })?;
    println!("{}\nok: {:.0?}", q.notes.join("\n"), start.elapsed());
    Ok(())
}
