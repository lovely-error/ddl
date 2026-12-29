// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/k3g_stage.ddl -o examples/k3g_stage.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module k3g_stage_core (
    input         clk,
    input         rst_n,
    input  [1:0]  iops_wsalt,
    output [1:0]  iops_rsalt,
    input  [63:0] iops_data,
    output [1:0]  uops_wsalt,
    input  [1:0]  uops_rsalt,
    output [97:0] uops_data
);

  reg [1:0] v_iops_rsalt_q;
  reg [48:0] v_uops_e0;
  reg [48:0] v_uops_e1;
  reg [1:0] v_uops_wsalt_q;

  wire v_iops_ridx = v_iops_rsalt_q[0] ^ v_iops_rsalt_q[1];
  wire [31:0] v_iops_item = v_iops_ridx ? iops_data[63:32] : iops_data[31:0];
  wire v_uops_full = v_uops_wsalt_q == (~uops_rsalt);
  wire v_uops_room = !v_uops_full;
  wire v_iops_empty = iops_wsalt == v_iops_rsalt_q;
  wire v_iops_xfer = !v_iops_empty;
  wire v_iops_empty_1 = iops_wsalt == v_iops_rsalt_q;
  wire v_iops_present = !v_iops_empty_1;
  wire [48:0] v_out = 49'd0;
  wire [48:0] w_28 = {v_iops_item[31:29], v_out[45:0]};
  wire [48:0] w_33 = {w_28[48:46], v_iops_item[28:26], w_28[42:0]};
  wire [48:0] w_37 = {w_33[48:43], v_iops_item[25:21], w_33[37:0]};
  wire [48:0] w_41 = {w_37[48:38], v_iops_item[20:16], w_37[32:0]};
  wire [48:0] w_47 = {w_41[48:33], {16'd0, v_iops_item[15:0]}, w_41[0]};
  wire [2:0] w_49 = v_iops_item[28:26];
  reg [48:0] w_56;
  wire v_taken = v_uops_room & v_iops_present;
  wire w_58 = v_iops_present & v_taken;
  wire v_consumed = v_iops_xfer & w_58;
  wire v_iops_take = v_iops_xfer & w_58;
  wire v_uops_push = v_uops_room & v_iops_present;
  wire v_uops_widx = v_uops_wsalt_q[0] ^ v_uops_wsalt_q[1];

  always @* begin
    case (w_49)
      3'd3, 3'd4: w_56 = {w_47[48:1], 1'b1};
      default: w_56 = {w_47[48:1], 1'b0};
    endcase
  end

  assign iops_rsalt = v_iops_rsalt_q;
  assign uops_wsalt = v_uops_wsalt_q;
  assign uops_data = {v_uops_e1, v_uops_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_iops_rsalt_q <= 2'd0;
      v_uops_e0 <= 49'd0;
      v_uops_e1 <= 49'd0;
      v_uops_wsalt_q <= 2'd0;
    end else begin
      v_iops_rsalt_q <= (v_iops_take ? (v_iops_rsalt_q ^ (v_iops_ridx ? 2'd2 : 2'd1)) : v_iops_rsalt_q);
      v_uops_e0 <= ((v_uops_push & (!v_uops_widx)) ? w_56 : v_uops_e0);
      v_uops_e1 <= ((v_uops_push & v_uops_widx) ? w_56 : v_uops_e1);
      v_uops_wsalt_q <= (v_uops_push ? (v_uops_wsalt_q ^ (v_uops_widx ? 2'd2 : 2'd1)) : v_uops_wsalt_q);
    end
  end

`ifdef SIMULATION
  always @(posedge clk) begin
    if (rst_n) begin
      if (!(((!(v_iops_present & v_taken)) | v_consumed))) $error("%m: @assert failed");
    end
  end
`endif

endmodule

module ddl_wport_to_salt_32 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [63:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [31:0] data_write_in
);

  reg [31:0] v_o_e0;
  reg [31:0] v_o_e1;
  reg [1:0] v_o_wsalt_q;

  wire v_o_widx = v_o_wsalt_q[0] ^ v_o_wsalt_q[1];
  wire v_o_full = v_o_wsalt_q == (~o_rsalt);
  wire v_room = !v_o_full;
  wire v_push = receive_en & v_room;

  assign can_receive = v_room;
  assign o_data = {v_o_e1, v_o_e0};
  assign o_wsalt = v_o_wsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_o_e0 <= 32'd0;
      v_o_e1 <= 32'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module ddl_salt_to_rport_49 (
    input         clk,
    input         rst_n,
    input  [1:0]  i_wsalt,
    output [1:0]  i_rsalt,
    input  [97:0] i_data,
    output        has_data,
    input         drop_item,
    output [48:0] data_read_out
);

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [48:0] v_i_item = v_i_ridx ? i_data[97:49] : i_data[48:0];
  wire v_take = v_has_item & drop_item;

  assign data_read_out = v_i_item;
  assign has_data = v_has_item;
  assign i_rsalt = v_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_rsalt_q <= 2'd0;
    end else begin
      v_rsalt_q <= (v_take ? (v_rsalt_q ^ (v_i_ridx ? 2'd2 : 2'd1)) : v_rsalt_q);
    end
  end

endmodule

module k3g_stage (
    input         clk,
    input         rst_n,
    output        iops_can_receive,
    input         iops_receive_en,
    input  [31:0] iops_data_write_in,
    output        uops_has_data,
    input         uops_drop_item,
    output [48:0] uops_data_read_out
);

  wire [1:0] iops_wsalt;
  wire [1:0] iops_rsalt;
  wire [63:0] iops_data;
  wire [1:0] uops_wsalt;
  wire [1:0] uops_rsalt;
  wire [97:0] uops_data;

  ddl_wport_to_salt_32 u_iops_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (iops_wsalt),
    .o_rsalt       (iops_rsalt),
    .o_data        (iops_data),
    .can_receive   (iops_can_receive),
    .receive_en    (iops_receive_en),
    .data_write_in (iops_data_write_in)
  );

  ddl_salt_to_rport_49 u_uops_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (uops_wsalt),
    .i_rsalt       (uops_rsalt),
    .i_data        (uops_data),
    .has_data      (uops_has_data),
    .drop_item     (uops_drop_item),
    .data_read_out (uops_data_read_out)
  );

  k3g_stage_core u_k3g_stage_core (
    .clk        (clk),
    .rst_n      (rst_n),
    .iops_wsalt (iops_wsalt),
    .iops_rsalt (iops_rsalt),
    .iops_data  (iops_data),
    .uops_wsalt (uops_wsalt),
    .uops_rsalt (uops_rsalt),
    .uops_data  (uops_data)
  );

endmodule
