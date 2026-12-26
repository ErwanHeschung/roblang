class matrix {
    static double[][] make(int size, int seed) {
        double[][] rows = new double[size][size];
        for (int i = 0; i < size; i++)
            for (int j = 0; j < size; j++) rows[i][j] = (i * seed + j) % 10;
        return rows;
    }

    static double[][] multiply(double[][] a, double[][] b, int size) {
        double[][] result = new double[size][size];
        for (int i = 0; i < size; i++) {
            double[] row = result[i];
            for (int k = 0; k < size; k++) {
                double factor = a[i][k];
                double[] other = b[k];
                for (int j = 0; j < size; j++) row[j] += factor * other[j];
            }
        }
        return result;
    }

    public static void main(String[] args) {
        int size = 1200;
        double total = 0;
        for (double[] row : multiply(make(size, 3), make(size, 7), size))
            for (double value : row) total += value;
        System.out.println((long) total);
    }
}
