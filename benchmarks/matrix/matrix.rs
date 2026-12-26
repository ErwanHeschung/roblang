fn make(size: usize, seed: usize) -> Vec<Vec<f64>> {
    let mut rows = Vec::new();
    for i in 0..size {
        let mut row = Vec::new();
        for j in 0..size {
            row.push(((i * seed + j) % 10) as f64);
        }
        rows.push(row);
    }
    rows
}

fn multiply(a: &[Vec<f64>], b: &[Vec<f64>], size: usize) -> Vec<Vec<f64>> {
    let mut result = Vec::new();
    for i in 0..size {
        let mut row = vec![0.0; size];
        for k in 0..size {
            let factor = a[i][k];
            let other = &b[k];
            for j in 0..size {
                row[j] += factor * other[j];
            }
        }
        result.push(row);
    }
    result
}

fn main() {
    let size = 1200;
    let result = multiply(&make(size, 3), &make(size, 7), size);
    let mut total = 0.0;
    for row in &result {
        total += row.iter().sum::<f64>();
    }
    println!("{}", total as i64);
}
