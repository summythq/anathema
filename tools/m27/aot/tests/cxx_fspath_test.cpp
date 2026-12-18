// std::filesystem through x86_64 libc++. A path is a std::string, which Apple's arm64 libc++ lays out differently from
// x86_64's (KNOWN-ISSUES C3), and the arm code builds its paths inline: every libc++.dylib export that takes or returns
// a path, a path::iterator, a directory_entry or a filesystem_error has to see its own layout (rt/aot_cxx.cpp). Before
// that, tev died in the dylib's filesystem_error constructor, copying a path it had misread (memmove from 0).
// Also the other libc++ exports that take a string (system_error, random_device, ofstream::open) and wstring.
// Build: clang++ -target arm64-apple-macos14 -O1 -std=c++17 tests/cxx_fspath_test.cpp -o cxx_fspath_test
// (on Linux add -isysroot <MacOSX.sdk> -fuse-ld=lld). The translation's output has to match cxx_fspath_test.expected.
#include <cerrno>
#include <chrono>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <random>
#include <set>
#include <string>
#include <system_error>

namespace fs = std::filesystem;
static const char *const LONG = "a-directory-name-long-enough-for-the-heap";

int main() {
  // thrown and caught here; the runtime builds what()
  try {
    throw fs::filesystem_error("one", fs::path("/first/path/long/enough/for/the/heap"), fs::path("/second/path/long/enough/for/the/heap"),
                               std::make_error_code(std::errc::io_error));
  } catch (const fs::filesystem_error &e) {
    printf("1 %s|%s|%s|%d\n", e.what(), e.path1().c_str(), e.path2().c_str(), e.code() == std::errc::io_error);
  }
  // thrown by libc++: path1 is the argument, path2 the (empty) working directory canonical() did not need
  try {
    (void)fs::canonical("/nonexistent-m27aot-fspath/a-path-long-enough-for-the-heap");
    puts("2 no throw");
  } catch (const fs::filesystem_error &e) {
    printf("2 %s|%s|[%s]|%d\n", e.what(), e.path1().c_str(), e.path2().c_str(), e.code() == std::errc::no_such_file_or_directory);
  }

  std::error_code ec;
  fs::path base = fs::temp_directory_path() / "m27aot-fspath-test";
  fs::remove_all(base, ec);
  printf("3 %d %d\n", (int)fs::create_directories(base / LONG / "sub" / LONG), (int)fs::is_directory(base / LONG / "sub"));
  fs::current_path(base);
  printf("4 %s\n", fs::current_path().filename().c_str());

  fs::path file = fs::path(LONG) / "file-with-a-name-long-enough.txt";
  {
    std::ofstream f;
    f.open(file.string());
    f << "twelve bytes";
  }
  printf("5 %d %ju %d\n", (int)fs::status(file).type(), (uintmax_t)fs::file_size(file), (int)fs::exists(fs::path(LONG) / "missing", ec));
  fs::file_status st = fs::status(fs::path(LONG) / "missing", ec);
  printf("6 %d %d\n", (int)st.type(), ec == std::errc::no_such_file_or_directory);
  try {
    fs::create_directories(file / "sub");
    puts("7 no throw");
  } catch (const fs::filesystem_error &e) {
    printf("7 %s|%s|%d\n", e.what(), e.path1().c_str(), e.code() == std::errc::not_a_directory);
  }

  fs::path c = fs::canonical(fs::path(LONG) / "sub" / ".." / "sub" / LONG);
  printf("8 %s\n", c.lexically_relative(fs::canonical(".")).c_str());

  std::set<std::string> names;
  for (const auto &e : fs::directory_iterator(LONG))
    names.insert(e.path().filename().string() + (e.is_directory() ? "/" : ""));
  std::string s;
  for (const auto &n : names)
    s += " " + n;
  printf("9%s\n", s.c_str());
  std::set<std::string> all;
  for (auto it = fs::recursive_directory_iterator(LONG); it != fs::recursive_directory_iterator(); ++it)
    all.insert(std::to_string(it.depth()) + ":" + it->path().lexically_relative(LONG).string());
  s.clear();
  for (const auto &n : all)
    s += " " + n;
  printf("10%s\n", s.c_str());

  fs::path p = fs::path("/usr/local") / LONG / "archive.tar.gz";
  printf("11 %s|%s|%s|%s|%s\n", p.filename().c_str(), p.stem().c_str(), p.extension().c_str(), p.parent_path().c_str(), p.root_path().c_str());
  s.clear();
  for (const auto &e : p)
    s += "[" + e.string() + "]";
  printf("12 %s\n", s.c_str());
  p.replace_extension("zst");
  auto last = p.end();
  --last;
  printf("13 %s %s %d\n", p.filename().c_str(), last->c_str(), fs::path("a/./b/../c").lexically_normal() == "a/c");
  printf("14 %d\n", fs::hash_value(fs::path("/x/") / LONG) == fs::hash_value(fs::path("/x//") / LONG));

  auto t = fs::last_write_time(file);
  fs::last_write_time(file, t - std::chrono::hours(24));
  printf("15 %d\n", (int)std::chrono::duration_cast<std::chrono::hours>(t - fs::last_write_time(file)).count());
  fs::rename(file, fs::path(LONG) / "renamed-file-with-a-long-name.txt");
  printf("16 %d %d %ju\n", (int)fs::exists(file), (int)fs::exists(fs::path(LONG) / "renamed-file-with-a-long-name.txt"), (uintmax_t)fs::remove_all(LONG));

  fs::directory_iterator gone(fs::path(LONG) / "gone", ec);
  printf("17 %d %d\n", gone == fs::directory_iterator(), ec == std::errc::no_such_file_or_directory);
  try {
    fs::directory_iterator d(fs::path(LONG) / "gone");
    puts("18 no throw");
  } catch (const fs::filesystem_error &e) {
    printf("18 %s|%s\n", e.what(), e.path1().c_str());
  }

  try {
    throw std::system_error(EACCES, std::generic_category(), std::string("a what argument long enough for the heap"));
  } catch (const std::system_error &e) {
    printf("19 %s|%d\n", e.what(), e.code().value());
  }
  std::random_device rd;
  (void)rd();
  puts("20 ok");
  printf("21 %s\n", std::make_error_code(std::errc::file_exists).message().c_str());
  std::wstring w = L"wide string long enough to be on the heap";
  w.append(3, L'!');
  printf("22 %zu %d %zu\n", w.size(), std::stoi(std::wstring(L"42")), std::to_wstring(1234567).size());

  fs::current_path("..");
  printf("23 %d\n", (int)fs::remove(base));
  return 0;
}
