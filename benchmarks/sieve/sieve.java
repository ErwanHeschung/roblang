class sieve {
    public static void main(String[] args) {
        int limit = 50_000_000;
        boolean[] isPrime = new boolean[limit];
        for (int i = 0; i < limit; i++) isPrime[i] = true;
        int count = 0;
        for (int i = 2; i < limit; i++) {
            if (!isPrime[i]) continue;
            count++;
            if (i <= 7071)
                for (int multiple = i * i; multiple < limit; multiple += i) isPrime[multiple] = false;
        }
        System.out.println(count);
    }
}
