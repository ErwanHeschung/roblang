struct Tree {
    left: Option<Box<Tree>>,
    right: Option<Box<Tree>>,
}

fn make(depth: i32) -> Box<Tree> {
    if depth == 0 {
        return Box::new(Tree { left: None, right: None });
    }
    let (left, right) = (Some(make(depth - 1)), Some(make(depth - 1)));
    Box::new(Tree { left, right })
}

fn count(tree: &Tree) -> i32 {
    let left = tree.left.as_ref().map_or(0, |left| count(left));
    let right = tree.right.as_ref().map_or(0, |right| count(right));
    left + right + 1
}

fn main() {
    let kept = make(20);
    let mut total = 0;
    for _ in 0..2000 {
        total += count(&make(12));
    }
    println!("{} {}", total, count(&kept));
}
