class Kestrel < Formula
  desc "Universal Rust coding agent harness with Code Mode, TUI, WASM, and Headless SDK"
  homepage "https://github.com/kunemi-group/kestrel"
  version "0.14.1"
  license "MIT"

  head do
    url "https://github.com/kunemi-group/kestrel.git", branch: "main"
    depends_on "rust" => :build
  end

  on_macos do
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "17a18c1665fe3eba0c76d81f8248a30a06abc8f7ec848577be0e342ea69c1150"
    end
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "e6dabbffbfe20f015f91c54d5df11046be689317ba2ca95984297289888e191d"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "12c9045dbe543935ab3ccf6b93a26ffa7e0cc583fb14f18353b12e3740b152c5"
    end
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "d68e81645f8e9257d170574d762cb1938da7551b37b7d328f89ea03e94cd8cd8"
    end
  end

  def install
    if build.head?
      system "cargo", "install", *std_cargo_args
      doc.install "README.md", "CHANGELOG.md", "kestrel.example.toml"
    else
      src_dir = Dir.glob("kestrel-v#{version}-*").find { |p| File.directory?(p) } || "."
      bin.install "#{src_dir}/kestrel"
      doc.install "#{src_dir}/README.md", "#{src_dir}/CHANGELOG.md", "#{src_dir}/kestrel.example.toml"
    end
    # Older versions cannot do this.
    if build.head? || version >= "0.10.0"
      generate_completions_from_executable(bin/"kestrel", "completions")
    end
  end

  test do
    assert_match "kestrel", shell_output("#{bin}/kestrel --version")
  end
end
