class trees {
    record Tree(Tree left, Tree right) {}

    static Tree make(int depth) {
        if (depth == 0) return new Tree(null, null);
        return new Tree(make(depth - 1), make(depth - 1));
    }

    static int count(Tree tree) {
        int left = tree.left() == null ? 0 : count(tree.left());
        int right = tree.right() == null ? 0 : count(tree.right());
        return left + right + 1;
    }

    public static void main(String[] args) {
        Tree kept = make(20);
        int total = 0;
        for (int i = 0; i < 2000; i++) total += count(make(12));
        System.out.println(total + " " + count(kept));
    }
}
