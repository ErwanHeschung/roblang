fn sort(items: &mut Vec<i32>, from: i32, to: i32) {
    if from >= to {
        return;
    }
    let pivot = items[(from + (to - from) / 2) as usize];
    let (mut low, mut high) = (from, to);
    while low <= high {
        while items[low as usize] < pivot {
            low += 1;
        }
        while items[high as usize] > pivot {
            high -= 1;
        }
        if low <= high {
            items.swap(low as usize, high as usize);
            low += 1;
            high -= 1;
        }
    }
    sort(items, from, high);
    sort(items, low, to);
}

fn main() {
    let mut items = Vec::new();
    let mut seed: i64 = 42;
    for _ in 0..8_000_000 {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        items.push((seed / 8) as i32);
    }
    let last = items.len() as i32 - 1;
    sort(&mut items, 0, last);
    println!("{} {} {}", items[0], items[4_000_000], items[7_999_999]);
}
