class Kestrel < Formula
  desc "Universal Rust coding agent harness with Code Mode, TUI, WASM, and Headless SDK"
  homepage "https://github.com/kunemi-group/kestrel"
  version "0.12.1"
  license "MIT"

  head do
    url "https://github.com/kunemi-group/kestrel.git", branch: "main"
    depends_on "rust" => :build
  end

  on_macos do
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "5070de2f7816f88d0334979f351bca3c13a1a42c173e52a4508e63c110cf0d7e"
    end
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "1d13456c74598c07481eb0f4e92543914d254dbcd853fd6f93d2b8d6268d638a"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "c20adb4776d5760ab0c008177180dea5d8e30311c8be88e03588dc497d30c185"
    end
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "9ea085796a6d016b18d00618f8f8b8abe3f8d686f663c3a50cf57bf179e43ca8"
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
