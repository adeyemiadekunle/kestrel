class Kestrel < Formula
  desc "Universal Rust coding agent harness with Code Mode, TUI, WASM, and Headless SDK"
  homepage "https://github.com/kunemi-group/kestrel"
  version "0.14.0"
  license "MIT"

  head do
    url "https://github.com/kunemi-group/kestrel.git", branch: "main"
    depends_on "rust" => :build
  end

  on_macos do
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "7ded024716b1915ad5473951aff1459d4d7b45837d20ab972131a71157a5852d"
    end
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "eee4a09d3f81b7a67aedf8a113dd98e116e72a86d898e90306f616ab727d7b9c"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "b04e016023213d143da8c5030fe6f67bce615dcfbb07a1116f47c3f33947377f"
    end
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "d22119ec9358732d3e0e72486bad9875a6e06f288a3e20f7063534b61b522f46"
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
