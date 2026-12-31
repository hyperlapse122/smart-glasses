import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;

// Run with the source launcher. Keeping the input as bits avoids a second
// rounding step in the comparison between the JVM and the Rust formatter.
final class DoubleOracle {
    public static void main(String[] args) throws Exception {
        if (Runtime.version().feature() < 19) {
            throw new IllegalStateException("Use a JDK with the revised Double.toString contract (19 or later).");
        }
        var reader = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.US_ASCII));
        var out = new PrintWriter(System.out);
        String hex;
        while ((hex = reader.readLine()) != null) {
            out.println(Double.toString(Double.longBitsToDouble(Long.parseUnsignedLong(hex, 16))));
        }
        out.flush();
    }
}
