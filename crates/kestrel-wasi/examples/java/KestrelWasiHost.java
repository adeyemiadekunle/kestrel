// Pure-JVM Java host embedding Kestrel's single-artifact WASI runtime via Chicory (zero JNI).
// Build first: ./scripts/build-wasi.sh dist/wasi-p1 wasm32-wasip1
import com.dylibso.chicory.runtime.ImportValues;
import com.dylibso.chicory.runtime.Instance;
import com.dylibso.chicory.wasi.WasiOptions;
import com.dylibso.chicory.wasi.WasiPreview1;
import com.dylibso.chicory.wasm.Parser;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;

public final class KestrelWasiHost {
    public static void main(String[] args) {
        String request =
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"execute_code\","
                + "\"params\":{\"code\":\"return 6 * 7;\"}}\n";
        ByteArrayOutputStream stdout = new ByteArrayOutputStream();
        WasiOptions options =
            WasiOptions.builder()
                .withStdin(new ByteArrayInputStream(request.getBytes(StandardCharsets.UTF_8)))
                .withStdout(stdout)
                .build();

        try (WasiPreview1 wasi = WasiPreview1.builder().withOptions(options).build()) {
            Instance.builder(Parser.parse(Path.of("dist/wasi-p1/kestrel-wasi.wasm")))
                .withImportValues(
                    ImportValues.builder().addFunction(wasi.toHostFunctions()).build())
                .build();
        }
        System.out.print(stdout.toString(StandardCharsets.UTF_8));
    }
}
