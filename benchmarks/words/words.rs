use std::collections::HashMap;

fn main() {
    let mut counts: HashMap<String, i32> = HashMap::new();
    let mut seed: i64 = 42;
    for _ in 0..5_000_000 {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        let word = format!("word{}", seed / 65536 % 20000);
        *counts.entry(word).or_insert(0) += 1;
    }
    let (mut most, mut total) = (0, 0);
    for (word, count) in &counts {
        most = most.max(*count);
        total += count * word.chars().count() as i32;
    }
    println!("{} {} {}", counts.len(), most, total);
}
