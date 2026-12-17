//! Copy from a (virtual) phone, then delete on it, the way the Phones page does.
use mtp_rs::{MtpDevice, VirtualDeviceConfig, VirtualStorageConfig};
use organiser::model::PhoneOrigin;
use organiser::phone::{self, PhoneInfo};
use std::fs;

#[test]
fn import_then_sync_deletes_only_agreed_files() {
    let dir = std::env::temp_dir().join(format!("organiser-phone-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let backing = dir.join("phone");
    fs::create_dir_all(backing.join("DCIM/Camera")).unwrap();
    fs::create_dir_all(backing.join("Documents")).unwrap();
    fs::write(backing.join("DCIM/Camera/IMG_1.jpg"), vec![1u8; 5000]).unwrap();
    fs::write(backing.join("DCIM/Camera/IMG_2.jpg"), vec![2u8; 7000]).unwrap();
    fs::write(backing.join("DCIM/Camera/notes.txt"), b"not media").unwrap();
    fs::write(backing.join("Documents/private.jpg"), vec![3u8; 100]).unwrap();

    let cfg = VirtualDeviceConfig {
        manufacturer: "Test".into(),
        model: "Virtual Phone".into(),
        serial: "virt-001".into(),
        storages: vec![VirtualStorageConfig {
            description: "Internal storage".into(),
            capacity: 1 << 30,
            backing_dir: backing.clone(),
            read_only: false,
        }],
        ..Default::default()
    };
    let info = PhoneInfo { id: "virt-001".into(), name: "Virtual Phone".into(), iphone: false };
    let mirror = dir.join("mirror");

    futures::executor::block_on(async {
        let dev = MtpDevice::builder().open_virtual(cfg).await.unwrap();
        let (files, errors) =
            phone::import_from(&dev, &info, &["DCIM/Camera".to_string()], true, &mirror, &|_, _, _| {}).await;
        assert!(errors.is_empty(), "{errors:?}");
        let mut names: Vec<_> = files.iter().map(|f| f.origin.phone_path.clone()).collect();
        names.sort();
        assert_eq!(names, vec!["DCIM/Camera/IMG_1.jpg", "DCIM/Camera/IMG_2.jpg"], "only media in chosen folders");
        for f in &files {
            assert_eq!(fs::metadata(&f.local).unwrap().len(), f.origin.size, "copied in full");
        }

        // Second import copies nothing new but still lists the files.
        let (again, _) =
            phone::import_from(&dev, &info, &["dcim/camera".to_string()], true, &mirror, &|_, _, _| {}).await;
        assert_eq!(again.len(), 2);

        let one = files.iter().find(|f| f.origin.phone_path.ends_with("IMG_1.jpg")).unwrap().origin.clone();
        // A file whose size changed on the phone since the preview must not be deleted.
        let changed = PhoneOrigin { size: 1, ..files.iter().find(|f| f.origin.phone_path.ends_with("IMG_2.jpg")).unwrap().origin.clone() };
        let (deleted, errs) = phone::delete_on(&dev, &[one.clone(), changed]).await;
        assert_eq!(deleted.len(), 1, "{errs:?}");
        assert_eq!(deleted[0].phone_path, one.phone_path);
        assert_eq!(errs.len(), 1, "size mismatch is reported");
    });

    assert!(!backing.join("DCIM/Camera/IMG_1.jpg").exists(), "deleted on phone");
    assert!(backing.join("DCIM/Camera/IMG_2.jpg").exists(), "changed file kept");
    assert!(backing.join("Documents/private.jpg").exists(), "other folders untouched");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ai_interpretation_flags_obvious_junk() {
    use organiser::clip;
    let tags = clip::TAGS.len();
    let mut tag_p = vec![0.0f32; tags];
    tag_p[0] = 0.8;
    tag_p[1] = 0.15;
    let keep = clip::KEEP.len();
    let junk = clip::JUNK.len();
    // Mostly "junk" with one clear winner.
    let mut judge = vec![0.0f32; keep + junk];
    judge[keep] = 0.8;
    judge[keep + 1] = 0.1;
    let a = clip::interpret(&tag_p, &judge);
    assert_eq!(a.verdict.as_str(), "delete");
    assert!(a.tags.contains(&clip::TAGS[0].0.to_string()));
    // Mostly "keep".
    let mut judge = vec![0.0f32; keep + junk];
    judge[0] = 0.9;
    let a = clip::interpret(&tag_p, &judge);
    assert_ne!(a.verdict.as_str(), "delete");
    // A receipt is only ever offered for review.
    let mut judge = vec![0.0f32; keep + junk];
    judge[keep + 4] = 0.95;
    assert_eq!(clip::interpret(&tag_p, &judge).verdict.as_str(), "review");
}
