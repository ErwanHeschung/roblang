struct Body {
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    mass: f64,
}

fn body(x: f64, y: f64, z: f64, vx: f64, vy: f64, vz: f64, mass: f64) -> Body {
    Body { x, y, z, vx, vy, vz, mass }
}

fn advance(bodies: &mut Vec<Body>, dt: f64) {
    for i in 0..bodies.len() {
        for j in i + 1..bodies.len() {
            let (a, b) = (&bodies[i], &bodies[j]);
            let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
            let (a_mass, b_mass) = (a.mass, b.mass);
            let square = dx * dx + dy * dy + dz * dz;
            let force = dt / (square * square.sqrt());
            let first = &mut bodies[i];
            first.vx -= dx * b_mass * force;
            first.vy -= dy * b_mass * force;
            first.vz -= dz * b_mass * force;
            let second = &mut bodies[j];
            second.vx += dx * a_mass * force;
            second.vy += dy * a_mass * force;
            second.vz += dz * a_mass * force;
        }
    }
    for body in bodies {
        body.x += dt * body.vx;
        body.y += dt * body.vy;
        body.z += dt * body.vz;
    }
}

fn energy(bodies: &[Body]) -> f64 {
    let mut total = 0.0;
    for (i, a) in bodies.iter().enumerate() {
        total += 0.5 * a.mass * (a.vx * a.vx + a.vy * a.vy + a.vz * a.vz);
        for b in &bodies[i + 1..] {
            let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
            total -= a.mass * b.mass / (dx * dx + dy * dy + dz * dz).sqrt();
        }
    }
    total
}

fn main() {
    let mut bodies = vec![
        body(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 39.5),
        body(4.84, -1.16, -0.1, 0.6, 2.81, -0.02, 0.037),
        body(8.34, 4.12, -0.4, -1.01, 1.82, 0.008, 0.011),
        body(12.89, -15.11, -0.22, 1.08, 0.86, -0.01, 0.0017),
        body(15.37, -25.9, 0.179, 0.979, 0.594, -0.034, 0.002),
    ];
    println!("{}", (energy(&bodies) * 1e9) as i64);
    for _ in 0..10_000_000 {
        advance(&mut bodies, 0.001);
    }
    println!("{}", (energy(&bodies) * 1e9) as i64);
}
