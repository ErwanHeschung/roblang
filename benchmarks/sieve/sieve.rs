fn main() {
    let limit = 50_000_000;
    let mut is_prime = Vec::new();
    for _ in 0..limit {
        is_prime.push(true);
    }
    let mut count = 0;
    for i in 2..limit {
        if !is_prime[i] {
            continue;
        }
        count += 1;
        if i <= 7071 {
            let mut multiple = i * i;
            while multiple < limit {
                is_prime[multiple] = false;
                multiple += i;
            }
        }
    }
    println!("{count}");
}
