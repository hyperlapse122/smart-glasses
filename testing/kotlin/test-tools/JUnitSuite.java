import java.util.ArrayList;
import java.util.Arrays;
import java.util.jar.JarFile;
import org.junit.Test;
import org.junit.runner.JUnitCore;
import org.junit.runner.Request;
import org.junit.runner.Result;
import org.junit.runner.notification.Failure;
import org.junit.runner.notification.RunListener;

class JUnitSuite {
    public static void main(String[] args) throws Exception {
        if (args.length < 1 || args.length > 3 ||
            (args.length > 1 && !args[1].equals("run") && !args[1].equals("list")) ||
            (args.length == 3 && (!args[1].equals("run") || !args[2].matches("[^#]+#[^#]+")))) {
            throw new IllegalArgumentException("Expected JAR [list | run [class#method]]");
        }
        var tests = new ArrayList<Class<?>>();
        try (var jar = new JarFile(args[0])) {
            var entries = jar.stream().map(entry -> entry.getName())
                .filter(name -> name.startsWith("dev/h82/") && name.endsWith(".class"))
                .filter(name -> !name.contains("$"))
                .sorted().toList();
            for (String name : entries) {
                Class<?> type = Class.forName(name.replace('/', '.').replaceFirst("\\.class$", ""),
                    false, JUnitSuite.class.getClassLoader());
                if (Arrays.stream(type.getMethods()).anyMatch(m -> m.isAnnotationPresent(Test.class))) {
                    tests.add(type);
                }
            }
        }
        if (tests.isEmpty()) throw new IllegalStateException("No JUnit tests in " + args[0]);
        if (args.length > 1 && args[1].equals("list")) {
            for (Class<?> type : tests) {
                Arrays.stream(type.getMethods()).filter(m -> m.isAnnotationPresent(Test.class))
                    .map(m -> type.getName() + "#" + m.getName()).sorted().forEach(System.out::println);
            }
            return;
        }
        JUnitCore junit = new JUnitCore();
        junit.addListener(new RunListener() {
            public void testAssumptionFailure(Failure failure) {
                System.out.println("Skipped " + failure.getDescription().getDisplayName());
            }
        });
        Result result;
        if (args.length == 3) {
            String[] selector = args[2].split("#", 2);
            Class<?> type = tests.stream().filter(t -> t.getName().equals(selector[0])).findFirst().orElseThrow();
            result = junit.run(Request.method(type, selector[1]));
        } else {
            result = junit.run(tests.toArray(Class<?>[]::new));
        }
        for (Failure failure : result.getFailures()) {
            System.err.println(failure);
            System.err.println(failure.getTrace());
        }
        int skipped = result.getAssumptionFailureCount();
        int passed = result.getRunCount() - result.getFailureCount() - skipped;
        int classes = args.length == 3 ? 1 : tests.size();
        System.out.printf("%d %s, %d passed, %d failed, %d skipped, %d ignored%n",
            classes, classes == 1 ? "class" : "classes", passed, result.getFailureCount(), skipped, result.getIgnoreCount());
        boolean requireAll = args.length > 1 && args[1].equals("run");
        if (!result.wasSuccessful() || passed == 0 ||
            (requireAll && (skipped != 0 || result.getIgnoreCount() != 0))) System.exit(1);
    }
}
