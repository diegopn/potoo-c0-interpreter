use super::{numeric, terminal};

pub(crate) fn header(name: &str) -> Option<&'static str> {
    Some(match name {
        "conio" => {
            "
            void print(string s);
            void println(string s);
            void printint(int n);
            void printbool(bool b);
            void printchar(char c);
            void flush();
            bool eof();
            string readline() /*@requires !eof(); @*/ ;
            void printf();
        "
        }
        "string" => {
            "
            int string_length(string s);
            char string_charat(string s, int n);
            string string_join(string a, string b);
            string string_sub(string s, int start, int end);
            bool string_equal(string a, string b);
            int string_compare(string a, string b);
            string string_frombool(bool b);
            string string_fromint(int i);
            string string_fromchar(char c) /*@requires c != '\\0'; @*/ ;
            string string_tolower(string s);
            char[] string_to_chararray(string s);
            string string_from_chararray(char[] A);
            bool string_terminated(char[] A, int n);
            int char_ord(char c);
            char char_chr(int n);
            string format();
        "
        }
        "parse" => {
            "
            bool* parse_bool(string s);
            int* parse_int(string s, int base);
            int num_tokens(string s);
            string[] parse_tokens(string s);
            bool int_tokens(string s, int base);
            int[] parse_ints(string s, int base) /*@requires int_tokens(s, base); @*/ ;
        "
        }
        "file" => {
            "
            struct file;
            typedef struct file* file_t;
            bool file_closed(file_t f);
            file_t file_read(string path);
            void file_close(file_t f);
            bool file_eof(file_t f);
            string file_readline(file_t f) /*@requires !file_eof(f); @*/ ;
        "
        }
        "args" => {
            "
            struct args { int argc; string[] argv; };
            void args_flag(string name, bool* value);
            void args_int(string name, int* value);
            void args_string(string name, string* value);
            typedef struct args* args_t;
            args_t args_parse();
        "
        }
        "img" => {
            "
            struct image;
            typedef struct image* image_t;
            image_t image_create(int width, int height);
            image_t image_clone(image_t image);
            void image_destroy(image_t image);
            image_t image_subimage(image_t image, int x, int y, int w, int h);
            image_t image_load(string path);
            void image_save(image_t image, string path);
            int image_width(image_t image);
            int image_height(image_t image);
            int[] image_data(image_t image);
        "
        }
        "rand" => numeric::RAND,
        "util" => numeric::UTIL,
        "fpt" => numeric::FPT,
        "dub" => numeric::DUB,
        "curses" => terminal::HEADER,
        _ => return None,
    })
}

pub(crate) fn is_formatted(name: &str) -> bool {
    matches!(name, "printf" | "format")
}
