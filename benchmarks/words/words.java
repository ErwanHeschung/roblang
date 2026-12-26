import java.util.HashMap;
import java.util.Map;

class words {
    public static void main(String[] args) {
        Map<String, Integer> counts = new HashMap<>();
        long seed = 42;
        for (int i = 0; i < 5_000_000; i++) {
            seed = (seed * 1103515245 + 12345) % 2147483648L;
            String word = "word" + seed / 65536 % 20000;
            counts.merge(word, 1, Integer::sum);
        }
        int most = 0, total = 0;
        for (Map.Entry<String, Integer> entry : counts.entrySet()) {
            most = Math.max(most, entry.getValue());
            total += entry.getValue() * entry.getKey().length();
        }
        System.out.println(counts.size() + " " + most + " " + total);
    }
}
