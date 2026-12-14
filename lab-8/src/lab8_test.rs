use crate::virtio::VirtioBlock;
use core::fmt::Debug;
use lab7_disk::file::{FileError, FileLayer};
use lab7_disk::ondisk::{KIND_DIR, KIND_FILE};

const DIRECT_EDGE: u32 = 10 * 4096 - 2;
const DOUBLE_EDGE: u32 = (10 + 2 * 1024) * 4096 - 2;

fn must<T, E: Debug>(result: Result<T, E>, step: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => {
            println!("lab-8 test: FAIL at {}: {:?}", step, error);
            loop {
                crate::arch::wait_for_interrupt();
            }
        }
    }
}

fn require(ok: bool, step: &str) {
    if !ok {
        println!("lab-8 test: FAIL at {}", step);
        loop {
            crate::arch::wait_for_interrupt();
        }
    }
}

fn verify_persisted(fs: &mut FileLayer<VirtioBlock>) {
    let small = must(fs.path_lookup("/small.txt"), "lookup small");
    let mut bytes = [0; 4];
    require(
        must(fs.inode_read(small, 4094, &mut bytes), "read small") == 4 && &bytes == b"EDGE",
        "small content",
    );
    must(fs.inode_put(small), "put small");

    let large = must(fs.path_lookup("/large.bin"), "lookup large");
    require(
        must(
            fs.inode_read(large, DIRECT_EDGE, &mut bytes),
            "read direct edge",
        ) == 4
            && &bytes == b"DIRE",
        "direct boundary",
    );
    require(
        must(
            fs.inode_read(large, DOUBLE_EDGE, &mut bytes),
            "read double edge",
        ) == 4
            && &bytes == b"DOUB",
        "double boundary",
    );
    must(fs.inode_put(large), "put large");

    let nested = must(fs.path_lookup("/AAA/BBB"), "lookup nested");
    let mut nested_data = [0; 6];
    require(
        must(fs.inode_read(nested, 0, &mut nested_data), "read nested") == 6
            && &nested_data == b"nested",
        "nested content",
    );
    must(fs.inode_put(nested), "put nested");
}

#[inline(never)]
pub fn run(fs: &mut FileLayer<VirtioBlock>) {
    let root = must(fs.inode_get(0), "get root");
    let (_, root_disk, _) = must(fs.inode_info(root), "root info");
    require(
        root_disk.kind == KIND_DIR && root_disk.nlink == 2,
        "root type",
    );
    for (name, inum) in [(".", 0), ("..", 0), ("ABCD.txt", 1), ("abcd.txt", 2)] {
        require(
            must(fs.dir_search(root, name), "seed entry") == Some(inum),
            "seed directory",
        );
    }
    let sample = must(fs.path_lookup("/ABCD.txt"), "sample lookup");
    let mut sample_data = [0; 30];
    let n = must(fs.inode_read(sample, 0, &mut sample_data), "sample read");
    require(n >= 8 && &sample_data[..8] == b"This is ", "sample content");
    must(fs.inode_put(sample), "sample put");
    println!("lab-8 mkfs root test: PASS");

    if let Ok(existing) = fs.path_lookup("/large.bin") {
        must(fs.inode_put(existing), "put existing");
        verify_persisted(fs);
        must(fs.inode_put(root), "put root after reboot");
        println!("lab-8 reboot persistence test: PASS");
        return;
    }

    let inode_count = must(fs.count_allocated(false), "inode count");
    let block_count = must(fs.count_allocated(true), "block count");
    require(inode_count == 3 && block_count == 3, "fresh image bitmaps");
    let one = must(fs.inode_create(KIND_FILE), "create one");
    let two = must(fs.inode_create(KIND_FILE), "create two");
    let duplicate = must(fs.inode_dup(one), "dup inode");
    require(one == duplicate, "same inode slot");
    must(fs.inode_put(one), "first put");
    require(
        must(fs.count_allocated(false), "after first put") == inode_count + 2,
        "deferred reclaim",
    );
    must(fs.inode_put(duplicate), "last put");
    must(fs.inode_put(two), "second inode put");
    require(
        must(fs.count_allocated(false), "after last put") == inode_count,
        "inode reclaim",
    );
    println!("lab-8 inode lifecycle test: PASS");

    let blocks_before = must(fs.count_allocated(true), "before block reclaim");
    let transient = must(fs.inode_create(KIND_FILE), "create sparse transient");
    must(
        fs.inode_write(transient, DOUBLE_EDGE + 2, b"X"),
        "write sparse transient",
    );
    let mut hole = [1; 4];
    require(
        must(fs.inode_read(transient, 0, &mut hole), "read sparse hole") == 4 && hole == [0; 4],
        "hole reads zero",
    );
    must(fs.inode_put(transient), "reclaim sparse transient");
    require(
        must(fs.count_allocated(true), "after block reclaim") == blocks_before,
        "data and index blocks reclaimed",
    );
    require(
        must(fs.count_allocated(false), "after inode reclaim") == inode_count,
        "transient inode reclaimed",
    );
    println!("lab-8 block reclaim test: PASS");

    let small = must(fs.inode_create(KIND_FILE), "create small");
    require(
        must(fs.inode_write(small, 4094, b"EDGE"), "write small") == 4,
        "small write",
    );
    let mut bytes = [0; 4];
    require(
        must(
            fs.inode_read(small, 4094, &mut bytes),
            "read small in memory",
        ) == 4
            && &bytes == b"EDGE",
        "small read",
    );
    must(fs.dir_create(root, "small.txt", small), "link small");
    must(fs.inode_put(small), "put small after link");

    let large = must(fs.inode_create(KIND_FILE), "create large");
    require(
        must(
            fs.inode_write(large, DIRECT_EDGE, b"DIRE"),
            "write direct edge",
        ) == 4,
        "direct write",
    );
    require(
        must(
            fs.inode_write(large, DOUBLE_EDGE, b"DOUB"),
            "write double edge",
        ) == 4,
        "double write",
    );
    let direct_n = must(
        fs.inode_read(large, DIRECT_EDGE, &mut bytes),
        "read direct edge in memory",
    );
    require(direct_n == 4 && &bytes == b"DIRE", "direct read");
    require(
        must(
            fs.inode_read(large, DOUBLE_EDGE, &mut bytes),
            "read double edge in memory",
        ) == 4
            && &bytes == b"DOUB",
        "double read",
    );
    must(fs.dir_create(root, "large.bin", large), "link large");
    must(fs.inode_put(large), "put large after link");
    println!("lab-8 direct-indirect test: PASS");

    let temporary = must(fs.inode_create(KIND_FILE), "create temporary");
    let temp_inum = must(fs.inode_info(temporary), "temp info").0;
    must(fs.dir_create(root, "temp.txt", temporary), "link temp");
    require(
        fs.dir_create(root, "temp.txt", temporary) == Err(FileError::DuplicateName),
        "duplicate name rejected",
    );
    require(
        must(fs.dir_search(root, "temp.txt"), "find temp") == Some(temp_inum),
        "temp found",
    );
    require(
        must(fs.dir_remove(root, "temp.txt"), "remove temp") == temp_inum,
        "temp removed",
    );
    require(
        must(fs.dir_search(root, "temp.txt"), "lookup removed") == None,
        "removed not found",
    );
    must(fs.inode_put(temporary), "reclaim temp");
    println!("lab-8 directory test: PASS");

    let folder = must(fs.inode_create(KIND_DIR), "create AAA");
    must(fs.init_directory(folder, 0), "initialize AAA");
    must(fs.dir_create(root, "AAA", folder), "link AAA");
    let child = must(fs.inode_create(KIND_FILE), "create BBB");
    must(fs.inode_write(child, 0, b"nested"), "write BBB");
    must(fs.dir_create(folder, "BBB", child), "link BBB");
    must(fs.inode_put(child), "put BBB");
    must(fs.inode_put(folder), "put AAA");
    let sample = must(fs.path_lookup("////ABCD.txt"), "repeated slash");
    must(fs.inode_put(sample), "put repeated slash");
    require(fs.path_lookup("/missing").is_err(), "missing path rejected");
    require(
        fs.path_lookup("/ABCD.txt/child") == Err(FileError::NotDirectory),
        "non-directory rejected",
    );
    let (parent, name) = must(fs.path_parent("/AAA/BBB"), "parent path");
    require(
        name == "BBB" && must(fs.dir_search(parent, name), "parent search").is_some(),
        "parent lookup",
    );
    must(fs.inode_put(parent), "put parent");
    must(fs.inode_put(root), "put root");
    println!("lab-8 absolute path test: PASS");

    fs.flush_buffers(8);
    verify_persisted(fs);
    println!("lab-8 flush readback test: PASS");
}
