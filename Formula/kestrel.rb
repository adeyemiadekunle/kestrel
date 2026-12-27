class Kestrel < Formula
  desc "Universal Rust coding agent harness with Code Mode, TUI, WASM, and Headless SDK"
  homepage "https://github.com/kunemi-group/kestrel"
  version "0.11.0"
  license "MIT"

  head do
    url "https://github.com/kunemi-group/kestrel.git", branch: "main"
    depends_on "rust" => :build
  end

  on_macos do
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "19014700f28327b5965b6a4dcf74180ac7476cd32105a577d5e3dec49402a621"
    end
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "f95f339e3b144da608e4f708ef348e00c51db63eb526c560e438f09c5686d5a1"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "e3da6549b35a0abdc516534afb1f9fe9577c3d9c9909f6ff9bebc159f0841f79"
    end
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "2399da89b04641328d3cea026aa8404cb88ec089e942fdabbaf644e35fce98ba"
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
