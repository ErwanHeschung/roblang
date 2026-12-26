import java.util.ArrayList;
import java.util.List;

class nbody {
    static class Body {
        double x, y, z, vx, vy, vz;
        final double mass;

        Body(double x, double y, double z, double vx, double vy, double vz, double mass) {
            this.x = x;
            this.y = y;
            this.z = z;
            this.vx = vx;
            this.vy = vy;
            this.vz = vz;
            this.mass = mass;
        }
    }

    static void advance(List<Body> bodies, double dt) {
        int count = bodies.size();
        for (int i = 0; i < count; i++) {
            Body a = bodies.get(i);
            for (int j = i + 1; j < count; j++) {
                Body b = bodies.get(j);
                double dx = a.x - b.x, dy = a.y - b.y, dz = a.z - b.z;
                double square = dx * dx + dy * dy + dz * dz;
                double force = dt / (square * Math.sqrt(square));
                a.vx -= dx * b.mass * force;
                a.vy -= dy * b.mass * force;
                a.vz -= dz * b.mass * force;
                b.vx += dx * a.mass * force;
                b.vy += dy * a.mass * force;
                b.vz += dz * a.mass * force;
            }
        }
        for (Body body : bodies) {
            body.x += dt * body.vx;
            body.y += dt * body.vy;
            body.z += dt * body.vz;
        }
    }

    static double energy(List<Body> bodies) {
        double total = 0;
        for (int i = 0; i < bodies.size(); i++) {
            Body a = bodies.get(i);
            total += 0.5 * a.mass * (a.vx * a.vx + a.vy * a.vy + a.vz * a.vz);
            for (int j = i + 1; j < bodies.size(); j++) {
                Body b = bodies.get(j);
                double dx = a.x - b.x, dy = a.y - b.y, dz = a.z - b.z;
                total -= a.mass * b.mass / Math.sqrt(dx * dx + dy * dy + dz * dz);
            }
        }
        return total;
    }

    public static void main(String[] args) {
        List<Body> bodies = new ArrayList<>(List.of(
            new Body(0, 0, 0, 0, 0, 0, 39.5),
            new Body(4.84, -1.16, -0.1, 0.6, 2.81, -0.02, 0.037),
            new Body(8.34, 4.12, -0.4, -1.01, 1.82, 0.008, 0.011),
            new Body(12.89, -15.11, -0.22, 1.08, 0.86, -0.01, 0.0017),
            new Body(15.37, -25.9, 0.179, 0.979, 0.594, -0.034, 0.002)));
        System.out.println((long) (energy(bodies) * 1e9));
        for (int step = 0; step < 10_000_000; step++) advance(bodies, 0.001);
        System.out.println((long) (energy(bodies) * 1e9));
    }
}
