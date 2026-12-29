// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/tagged.ddl -o examples/tagged.v --export build_read,build_write,serve
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module build_read (
    input  [7:0]  page,
    input  [7:0]  off,
    output [17:0] r
);

  assign r = {2'd1, {page, off}};

endmodule

module build_write (
    input  [7:0]  d,
    output [17:0] r
);

  assign r = {2'd2, d, 8'd0};

endmodule

module serve (
    input  [17:0] r,
    output        is_store,
    output [7:0]  page,
    output [7:0]  data
);

  wire [1:0] v_req_e_tag = r[17:16];
  wire [15:0] v_a = r[15:0];
  wire [7:0] v_d = r[15:8];
  reg [7:0] w_11;
  reg w_12;
  reg [7:0] w_13;

  always @* begin
    case (v_req_e_tag)
      2'd1: w_11 = v_a[15:8];
      default: w_11 = 8'd0;
    endcase
  end

  always @* begin
    case (v_req_e_tag)
      2'd0: w_12 = 1'b0;
      2'd1: w_12 = 1'b0;
      2'd2: w_12 = 1'b1;
      default: w_12 = 1'b0;
    endcase
  end

  always @* begin
    case (v_req_e_tag)
      2'd2: w_13 = v_d;
      default: w_13 = 8'd0;
    endcase
  end

  assign is_store = w_12;
  assign page = w_11;
  assign data = w_13;

endmodule
