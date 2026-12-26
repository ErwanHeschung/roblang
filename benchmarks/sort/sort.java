class sort {
    static void sort(int[] items, int from, int to) {
        if (from >= to) return;
        int pivot = items[from + (to - from) / 2];
        int low = from, high = to;
        while (low <= high) {
            while (items[low] < pivot) low++;
            while (items[high] > pivot) high--;
            if (low <= high) {
                int item = items[low];
                items[low] = items[high];
                items[high] = item;
                low++;
                high--;
            }
        }
        sort(items, from, high);
        sort(items, low, to);
    }

    public static void main(String[] args) {
        int[] items = new int[8_000_000];
        long seed = 42;
        for (int i = 0; i < items.length; i++) {
            seed = (seed * 1103515245 + 12345) % 2147483648L;
            items[i] = (int) (seed / 8);
        }
        sort(items, 0, items.length - 1);
        System.out.println(items[0] + " " + items[4_000_000] + " " + items[7_999_999]);
    }
}
